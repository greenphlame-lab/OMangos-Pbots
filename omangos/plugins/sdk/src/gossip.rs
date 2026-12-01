//! The `GossipMenu` builder — assemble a menu, then send it in one batched host call.
//!
//! Replaces Eluna's stateful `GossipClearMenu` → N×`GossipMenuAddItem` → `GossipSendMenu` dance
//! with a single value the host applies atomically: the clear/add/send invariant becomes
//! unrepresentable.

use crate::enums::Icon;
use crate::mangos::scripting::game_types::{GossipItem, GossipSource};
use crate::player::Player;

/// A gossip menu under construction. Build with [`GossipMenu::new`] + [`GossipMenu::item`], then
/// [`GossipMenu::send`].
pub struct GossipMenu {
    menu_id: u32,
    text_id: u32,
    items: Vec<GossipItem>,
}

impl GossipMenu {
    /// Starts a menu with the given menu id (and the default greeting text). Set a specific
    /// greeting with [`GossipMenu::text_id`].
    #[must_use]
    pub fn new(menu_id: u32) -> Self {
        Self {
            menu_id,
            text_id: 0,
            items: Vec::new(),
        }
    }

    /// Sets the npc-text id shown as the menu's greeting.
    #[must_use]
    pub fn text_id(mut self, text_id: u32) -> Self {
        self.text_id = text_id;
        self
    }

    /// Appends a selectable row. `sender`/`action` are echoed back to `on_gossip_select` so the
    /// plugin knows which row was chosen.
    #[must_use]
    pub fn item(mut self, icon: Icon, text: impl Into<String>, sender: u32, action: u32) -> Self {
        self.items.push(GossipItem {
            icon: icon.id(),
            text: text.into(),
            sender,
            action,
        });
        self
    }

    /// Sends the menu to `player`, opened from `source` (the npc, or the player's self-menu).
    pub fn send(self, player: Player<'_>, source: GossipSource) {
        player.send_gossip_menu(self.text_id, source, self.menu_id, &self.items);
    }

    /// The number of rows added so far.
    #[must_use]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether no rows have been added.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builder_accumulates_rows_in_order() {
        // Arrange / Act
        let menu = GossipMenu::new(42)
            .text_id(100)
            .item(Icon::Chat, "First", 1, 10)
            .item(Icon::Vendor, "Second", 1, 11);

        // Assert
        assert_eq!(menu.len(), 2);
        assert_eq!(menu.items[0].text, "First");
        assert_eq!(menu.items[0].icon, Icon::Chat.id());
        assert_eq!(menu.items[1].action, 11);
    }
}
