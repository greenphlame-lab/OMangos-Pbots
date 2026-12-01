//! The bot text catalog, read straight from the playerbots checkout's
//! `sql/world/ai_playerbot_texts.sql` (the file `dbtool import` loads), so a scenario can tell which
//! category a line a bot said came from: `suggest_instance`, `hello`, `goodbye`, …
//!
//! A line matches a template when the template's literal pieces — the text between its
//! placeholders (`%zone_name`, `%s`, `<target>`, …) — appear in the line in order, the first at its
//! start and the last at its end. That is exactly what a placeholder substitution can produce.

use std::path::Path;

use anyhow::{Context as _, bail};

/// One catalog line: its category and its template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    pub name: String,
    pub text: String,
}

/// The catalog.
#[derive(Debug, Clone, Default)]
pub struct Catalog {
    templates: Vec<Template>,
}

impl Catalog {
    /// Read the `ai_playerbot_texts` rows from the upstream SQL file at `path`.
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let sql = std::fs::read_to_string(path)
            .with_context(|| format!("reading the bot text catalog {}", path.display()))?;
        let catalog = Self::parse(&sql)?;
        if catalog.templates.is_empty() {
            bail!("{} holds no ai_playerbot_texts rows", path.display());
        }
        Ok(catalog)
    }

    /// Parse every `ai_playerbot_texts` INSERT (`INSERT INTO … (…) VALUES (…), …;`) in `sql`.
    pub fn parse(sql: &str) -> anyhow::Result<Self> {
        const HEAD: &str = "INSERT INTO `ai_playerbot_texts` (";
        let mut templates = Vec::new();
        let mut rest = sql;
        while let Some(at) = rest.find(HEAD) {
            let after = rest.get(at + HEAD.len()..).unwrap_or_default();
            let close = after
                .find(')')
                .context("an INSERT column list is not closed")?;
            let columns: Vec<String> = after
                .get(..close)
                .unwrap_or_default()
                .split(',')
                .map(|c| c.trim().trim_matches('`').to_owned())
                .collect();
            let name_at = columns
                .iter()
                .position(|c| c == "name")
                .context("an INSERT has no `name` column")?;
            let text_at = columns
                .iter()
                .position(|c| c == "text")
                .context("an INSERT has no `text` column")?;
            let body = after.get(close + 1..).unwrap_or_default();
            let values = body.find("VALUES").context("an INSERT has no VALUES")?;
            let (rows, used) = tuples(body.get(values + "VALUES".len()..).unwrap_or_default());
            for row in rows {
                if let (Some(name), Some(text)) = (row.get(name_at), row.get(text_at)) {
                    templates.push(Template {
                        name: name.clone(),
                        text: text.clone(),
                    });
                }
            }
            rest = body
                .get(values + "VALUES".len() + used..)
                .unwrap_or_default();
        }
        Ok(Self { templates })
    }

    /// How many lines the catalog holds.
    pub fn len(&self) -> usize {
        self.templates.len()
    }

    /// Whether the catalog is empty.
    pub fn is_empty(&self) -> bool {
        self.templates.is_empty()
    }

    /// The category of the most specific template `line` can be an instance of (the one with the
    /// most literal text — `Hello there!` is a `hello` line, not an instance of a bare
    /// `%my_role!`), if any, among the categories `wanted` accepts.
    pub fn category_of(&self, line: &str, wanted: impl Fn(&str) -> bool) -> Option<&str> {
        self.templates
            .iter()
            .filter(|t| wanted(&t.name) && matches_template(&t.text, line))
            .max_by_key(|t| {
                literal_pieces(&t.text)
                    .iter()
                    .map(|p| p.len())
                    .sum::<usize>()
            })
            .map(|t| t.name.as_str())
    }
}

/// The literal pieces of `template` between its placeholders: `%name` (letters, digits, `_`) and
/// `<name>`.
fn literal_pieces(template: &str) -> Vec<&str> {
    let mut pieces = Vec::new();
    let bytes = template.as_bytes();
    let (mut start, mut i) = (0, 0);
    while i < bytes.len() {
        let end = match bytes.get(i) {
            Some(b'%') => {
                let mut j = i + 1;
                while bytes
                    .get(j)
                    .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
                {
                    j += 1;
                }
                (j > i + 1).then_some(j)
            }
            Some(b'<') => template
                .get(i..)
                .and_then(|s| s.find('>'))
                .map(|k| i + k + 1)
                .filter(|&j| {
                    template.get(i + 1..j - 1).is_some_and(|inner| {
                        !inner.is_empty()
                            && inner
                                .chars()
                                .all(|c| c.is_ascii_lowercase() || c == ' ' || c == '_')
                    })
                }),
            _ => None,
        };
        if let Some(j) = end {
            pieces.push(template.get(start..i).unwrap_or_default());
            start = j;
            i = j;
        } else {
            i += 1;
        }
    }
    pieces.push(template.get(start..).unwrap_or_default());
    pieces
}

/// Whether `line` can be `template` with its placeholders filled in.
pub fn matches_template(template: &str, line: &str) -> bool {
    let pieces = literal_pieces(template);
    if pieces.len() == 1 {
        return template == line;
    }
    let (Some(first), Some(last)) = (pieces.first(), pieces.last()) else {
        return false;
    };
    if !line.starts_with(first) || !line.ends_with(last) || line.len() < first.len() + last.len() {
        return false;
    }
    let mut at = first.len();
    let end = line.len() - last.len();
    for piece in pieces.iter().skip(1).take(pieces.len().saturating_sub(2)) {
        let Some(found) = line.get(at..end).and_then(|s| s.find(piece)) else {
            return false;
        };
        at += found + piece.len();
    }
    true
}

/// Parse SQL value tuples `(…), (…);` from the start of `body`; returns the rows and how many bytes
/// were consumed (to the closing `;`). Skips `--` and `/* */` comments between tuples; strings take
/// backslash escapes and doubled quotes.
fn tuples(body: &str) -> (Vec<Vec<String>>, usize) {
    let chars: Vec<(usize, char)> = body.char_indices().collect();
    let mut rows = Vec::new();
    let mut i = 0;
    let at = |i: usize| chars.get(i).map(|&(_, c)| c);
    while let Some(c) = at(i) {
        match c {
            '-' if at(i + 1) == Some('-') => {
                while at(i).is_some_and(|c| c != '\n') {
                    i += 1;
                }
            }
            '/' if at(i + 1) == Some('*') => {
                i += 2;
                while at(i).is_some() && !(at(i) == Some('*') && at(i + 1) == Some('/')) {
                    i += 1;
                }
                i += 2;
            }
            ';' => {
                let used = chars.get(i).map_or(body.len(), |&(b, _)| b + 1);
                return (rows, used);
            }
            '(' => {
                i += 1;
                let mut row = Vec::new();
                loop {
                    match at(i) {
                        None => return (rows, body.len()),
                        Some('\'') => {
                            i += 1;
                            let mut s = String::new();
                            while let Some(c) = at(i) {
                                match c {
                                    '\\' => {
                                        if let Some(n) = at(i + 1) {
                                            s.push(match n {
                                                'n' => '\n',
                                                'r' => '\r',
                                                't' => '\t',
                                                other => other,
                                            });
                                        }
                                        i += 2;
                                    }
                                    '\'' if at(i + 1) == Some('\'') => {
                                        s.push('\'');
                                        i += 2;
                                    }
                                    '\'' => {
                                        i += 1;
                                        break;
                                    }
                                    other => {
                                        s.push(other);
                                        i += 1;
                                    }
                                }
                            }
                            row.push(s);
                        }
                        Some(')') => {
                            i += 1;
                            break;
                        }
                        Some(c) if c == ',' || c.is_whitespace() => i += 1,
                        Some(_) => {
                            let mut s = String::new();
                            while let Some(c) = at(i).filter(|c| {
                                c.is_ascii_alphanumeric() || *c == '-' || *c == '.' || *c == '_'
                            }) {
                                s.push(c);
                                i += 1;
                            }
                            if s.is_empty() {
                                i += 1;
                            } else {
                                row.push(s);
                            }
                        }
                    }
                }
                rows.push(row);
            }
            _ => i += 1,
        }
    }
    (rows, body.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SQL: &str = "DROP TABLE IF EXISTS `ai_playerbot_texts`;\n\
        INSERT INTO `ai_playerbot_texts` (`name`, `text`, `say_type`, `reply_type`, `text_loc1`) VALUES\n\
        -- strings\n\
        ('string_unknown_area', 'somewhere', 0, 0, ''),\n\
        ('suggest_instance', 'Anybody up for %instance_name?', 0, 0, ''),\n\
        ('hello', 'It\\'s good to meet you.', 0, 0, 'Hola');\n\
        INSERT INTO `ai_playerbot_texts` (`name`,`text`,`say_type`,`reply_type`) VALUES \n\
        ('taunt','<target>, you fight like a dairy farmer!',0,0),\n\
        /* a comment */\n\
        ('suggest_something','%zone_name: where is everyone?',0,0);\n\
        INSERT INTO `ai_playerbot_texts_chance` (`id`, `name`, `probability`) VALUES (1, 'taunt', 30);";

    #[test]
    fn every_insert_block_is_read_with_its_escapes() {
        let catalog = Catalog::parse(SQL).expect("parses");
        assert_eq!(catalog.len(), 5);
        assert_eq!(
            catalog.category_of("It's good to meet you.", |_| true),
            Some("hello")
        );
    }

    #[test]
    fn a_filled_line_matches_its_template_and_nothing_else() {
        let catalog = Catalog::parse(SQL).expect("parses");
        let any = |_: &str| true;
        assert_eq!(
            catalog.category_of("Anybody up for Deadmines?", any),
            Some("suggest_instance")
        );
        assert_eq!(
            catalog.category_of("Elwynn Forest: where is everyone?", any),
            Some("suggest_something")
        );
        assert_eq!(
            catalog.category_of("Bob, you fight like a dairy farmer!", any),
            Some("taunt")
        );
        assert_eq!(catalog.category_of("buying Linen Cloth", any), None);
        assert_eq!(
            catalog.category_of("Anybody up for Deadmines?", |n| n.starts_with("hello")),
            None
        );
    }

    #[test]
    fn the_most_specific_template_names_the_category() {
        let catalog = Catalog::parse(
            "INSERT INTO `ai_playerbot_texts` (`name`,`text`) VALUES \
             ('suggest_something','%my_role!'),('hello','Hello there!');",
        )
        .expect("parses");
        assert_eq!(catalog.category_of("Hello there!", |_| true), Some("hello"));
        assert_eq!(
            catalog.category_of("Paladin!", |_| true),
            Some("suggest_something")
        );
    }

    #[test]
    fn a_template_without_placeholders_must_match_exactly() {
        assert!(matches_template("Hello!", "Hello!"));
        assert!(!matches_template("Hello!", "Hello!!"));
        assert!(matches_template("%a and %b", "x and y"));
        assert!(!matches_template("%a and %b", "x or y"));
    }
}
