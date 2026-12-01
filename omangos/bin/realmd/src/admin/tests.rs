//! Integration tests for the gRPC admin endpoint.
//!
//! These require the dev Postgres (docker-compose) and are `#[ignore]`d so the default suite stays
//! DB-free; run them with `cargo nextest run -p realmd --run-ignored all`. Each test starts the
//! gRPC service on an ephemeral loopback port, drives it through the generated tonic client, and
//! cleans up its rows.

use std::time::Duration;

use admin_proto::v1::admin_service_client::AdminServiceClient;
use admin_proto::v1::{
    AccountActivity, AccountKindFilter, BanAccountRequest, BanIpRequest, CreateAccountRequest,
    CreateDownloadRequest, DeleteAccountRequest, DeleteDownloadRequest, DownloadKind,
    DownloadPlatform, GetAccountRequest, GetRegistrationStatusRequest, ListAccountActivityRequest,
    ListAccountsRequest, ListDownloadsRequest, ListRealmsRequest, ReorderDownloadsRequest,
    SetGmLevelRequest, SetPasswordRequest, SetRegistrationOpenRequest, UnbanAccountRequest,
    UnbanIpRequest, WipeBotsRequest,
};
use anyhow::{Context, Result};
use sqlx::PgPool;
use tonic::Code;
use tonic::transport::Channel;

const PASSWORD: &str = "secret";

/// Connects to the dev Postgres and applies the realm migrations.
async fn dev_pool() -> Result<PgPool> {
    let pool = db::DbConfig {
        url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
        ..db::DbConfig::default()
    }
    .connect()
    .await
    .context("connecting to Postgres")?;
    db::REALMD_MIGRATIONS.run(&pool).await?;
    Ok(pool)
}

/// A short unique suffix so reruns don't collide (account names are capped at 16 characters).
fn unique_suffix() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock after epoch")
        .as_nanos()
        % 1_000_000_000
}

/// Starts the admin gRPC service on an ephemeral loopback port and returns a connected client.
async fn start_server(pool: PgPool) -> Result<AdminServiceClient<Channel>> {
    // Reserve a free port, then hand it to the server (a small TOCTOU window, fine for tests).
    let listener = std::net::TcpListener::bind("127.0.0.1:0").context("reserving a port")?;
    let port = listener.local_addr()?.port();
    drop(listener);
    let bind = format!("127.0.0.1:{port}");
    tokio::spawn(async move {
        let _ = super::serve(&bind, pool, std::future::pending()).await;
    });

    let url = format!("http://127.0.0.1:{port}");
    for _ in 0..50 {
        if let Ok(client) = AdminServiceClient::connect(url.clone()).await {
            return Ok(client);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    anyhow::bail!("gRPC admin server did not come up on {url}")
}

#[tokio::test]
#[ignore = "requires a running Postgres (docker-compose)"]
async fn account_lifecycle_round_trips() -> Result<()> {
    let pool = dev_pool().await?;
    let mut client = start_server(pool.clone()).await?;
    let name = format!("itl{}", unique_suffix());

    // Create → the reply reflects the new account.
    let created = client
        .create_account(CreateAccountRequest {
            name: name.clone(),
            password: PASSWORD.to_owned(),
            email: "who@example.test".to_owned(),
        })
        .await?
        .into_inner();
    assert_eq!(created.username, name);
    assert_eq!(created.email, "who@example.test");
    assert_eq!(created.security_level, 0);
    assert!(!created.banned);

    // The account is stored with a non-empty SRP6 salt + verifier (the secrets realmd's login path
    // reads). They are generated over a *random* salt, so the exact bytes aren't reproducible here;
    // the end-to-end "can log in" proof is the manual grpcurl + logon smoke test.
    let secrets: (Vec<u8>, Vec<u8>) = sqlx::query_as(
        "SELECT salt, password_verifier FROM realm.account WHERE lower(username) = lower($1)",
    )
    .bind(&name)
    .fetch_one(&pool)
    .await?;
    assert_eq!(secrets.0.len(), auth::KEY_LEN, "salt is 32 bytes");
    assert_eq!(secrets.1.len(), auth::KEY_LEN, "verifier is 32 bytes");

    // Set GM level → the reply shows it.
    let promoted = client
        .set_gm_level(SetGmLevelRequest {
            name: name.clone(),
            level: 3,
        })
        .await?
        .into_inner();
    assert_eq!(promoted.security_level, 3);

    // Change the password (no error).
    client
        .set_password(SetPasswordRequest {
            name: name.clone(),
            new_password: "newpass".to_owned(),
        })
        .await?;

    // Delete → the account is gone.
    client
        .delete_account(DeleteAccountRequest {
            name: name.clone(),
            force: false,
        })
        .await?;
    let missing = client
        .get_account(GetAccountRequest { name })
        .await
        .expect_err("account was deleted");
    assert_eq!(missing.code(), Code::NotFound);
    Ok(())
}

#[tokio::test]
#[ignore = "requires a running Postgres (docker-compose)"]
async fn registration_toggle_round_trips() -> Result<()> {
    let pool = dev_pool().await?;
    let mut client = start_server(pool).await?;

    // Close → the reply and a fresh status both report closed.
    let closed = client
        .set_registration_open(SetRegistrationOpenRequest { open: false })
        .await?
        .into_inner();
    assert!(!closed.open);
    let status = client
        .get_registration_status(GetRegistrationStatusRequest {})
        .await?
        .into_inner();
    assert!(!status.open);

    // Re-open → back to open (and leave the shared singleton in its default state).
    let opened = client
        .set_registration_open(SetRegistrationOpenRequest { open: true })
        .await?
        .into_inner();
    assert!(opened.open);
    Ok(())
}

#[tokio::test]
#[ignore = "requires a running Postgres (docker-compose)"]
async fn duplicate_create_is_already_exists() -> Result<()> {
    let pool = dev_pool().await?;
    let mut client = start_server(pool.clone()).await?;
    let name = format!("itd{}", unique_suffix());

    let request = || CreateAccountRequest {
        name: name.clone(),
        password: PASSWORD.to_owned(),
        email: String::new(),
    };
    client.create_account(request()).await?;
    let duplicate = client
        .create_account(request())
        .await
        .expect_err("duplicate");
    assert_eq!(duplicate.code(), Code::AlreadyExists);

    cleanup_account(&pool, &name).await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires a running Postgres (docker-compose)"]
async fn over_long_name_is_invalid_argument() -> Result<()> {
    let pool = dev_pool().await?;
    let mut client = start_server(pool).await?;

    let too_long = client
        .create_account(CreateAccountRequest {
            name: "thisnameiswaytoolong".to_owned(), // 20 > 16
            password: PASSWORD.to_owned(),
            email: String::new(),
        })
        .await
        .expect_err("name too long");
    assert_eq!(too_long.code(), Code::InvalidArgument);
    Ok(())
}

#[tokio::test]
#[ignore = "requires a running Postgres (docker-compose)"]
async fn ban_then_unban_toggles_the_flag() -> Result<()> {
    let pool = dev_pool().await?;
    let mut client = start_server(pool.clone()).await?;
    let name = format!("itb{}", unique_suffix());

    client
        .create_account(CreateAccountRequest {
            name: name.clone(),
            password: PASSWORD.to_owned(),
            email: String::new(),
        })
        .await?;

    let banned = client
        .ban_account(BanAccountRequest {
            name: name.clone(),
            reason: "testing".to_owned(),
            duration_secs: 0, // permanent
            banned_by: "itest".to_owned(),
        })
        .await?
        .into_inner();
    assert!(banned.banned, "account should read as banned");

    let unbanned = client
        .unban_account(UnbanAccountRequest {
            name: name.clone(),
            unbanned_by: "itest".to_owned(),
        })
        .await?
        .into_inner();
    assert!(!unbanned.banned, "account should read as unbanned");

    cleanup_account(&pool, &name).await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires a running Postgres (docker-compose)"]
async fn ban_ip_round_trips() -> Result<()> {
    let pool = dev_pool().await?;
    let mut client = start_server(pool.clone()).await?;
    // A unique documentation-range IP so reruns don't collide.
    let octet = u8::try_from(unique_suffix() % 254).unwrap_or(1) + 1;
    let ip = format!("203.0.113.{octet}");

    client
        .ban_ip(BanIpRequest {
            ip: ip.clone(),
            reason: "testing".to_owned(),
            duration_secs: 0,
            banned_by: "itest".to_owned(),
        })
        .await?;
    assert!(ip_banned(&pool, &ip).await?, "ip should be banned");

    client.unban_ip(UnbanIpRequest { ip: ip.clone() }).await?;
    assert!(!ip_banned(&pool, &ip).await?, "ip should be unbanned");
    Ok(())
}

#[tokio::test]
#[ignore = "requires a running Postgres (docker-compose)"]
async fn delete_with_characters_is_refused_then_forced() -> Result<()> {
    let pool = dev_pool().await?;
    let mut client = start_server(pool.clone()).await?;
    let name = format!("itc{}", unique_suffix());

    let id = client
        .create_account(CreateAccountRequest {
            name: name.clone(),
            password: PASSWORD.to_owned(),
            email: String::new(),
        })
        .await?
        .into_inner()
        .id;
    insert_character(&pool, id, &format!("Char{}", unique_suffix() % 100_000)).await?;

    // A plain delete is refused while the account owns characters.
    let refused = client
        .delete_account(DeleteAccountRequest {
            name: name.clone(),
            force: false,
        })
        .await
        .expect_err("delete refused");
    assert_eq!(refused.code(), Code::FailedPrecondition);

    // A forced delete removes the characters and the account.
    client
        .delete_account(DeleteAccountRequest {
            name: name.clone(),
            force: true,
        })
        .await?;
    let gone = client
        .get_account(GetAccountRequest { name })
        .await
        .expect_err("account deleted");
    assert_eq!(gone.code(), Code::NotFound);
    Ok(())
}

#[tokio::test]
#[ignore = "requires a running Postgres (docker-compose)"]
async fn list_realms_includes_an_inserted_realm() -> Result<()> {
    let pool = dev_pool().await?;
    let mut client = start_server(pool.clone()).await?;
    let realm_name = format!("itrealm{}", unique_suffix());

    sqlx::query("INSERT INTO realm.list (name, address, port, client_builds) VALUES ($1, '127.0.0.1', 8085, $2)")
        .bind(&realm_name)
        .bind(vec![5875_i32])
        .execute(&pool)
        .await
        .context("inserting test realm")?;

    let realms = client
        .list_realms(ListRealmsRequest {})
        .await?
        .into_inner()
        .realms;
    assert!(
        realms.iter().any(|realm| realm.name == realm_name),
        "the inserted realm should appear in the admin realm list"
    );

    sqlx::query("DELETE FROM realm.list WHERE name = $1")
        .bind(&realm_name)
        .execute(&pool)
        .await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires a running Postgres (docker-compose)"]
async fn list_accounts_matches_a_prefix() -> Result<()> {
    let pool = dev_pool().await?;
    let mut client = start_server(pool.clone()).await?;
    // A distinctive prefix so the assertion is robust against other accounts in the dev DB.
    let prefix = format!("itla{}", unique_suffix());
    let name = format!("{prefix}x");

    client
        .create_account(CreateAccountRequest {
            name: name.clone(),
            password: PASSWORD.to_owned(),
            email: String::new(),
        })
        .await?;

    let usernames = client
        .list_accounts(ListAccountsRequest {
            prefix: prefix.clone(),
            limit: 10,
        })
        .await?
        .into_inner()
        .usernames;
    assert_eq!(
        usernames,
        vec![name.clone()],
        "only the prefixed account matches"
    );

    cleanup_account(&pool, &name).await;
    Ok(())
}

/// Whether `ip` is in `realm.ip_banned`.
async fn ip_banned(pool: &PgPool, ip: &str) -> Result<bool> {
    let row: Option<(i32,)> = sqlx::query_as("SELECT 1 FROM realm.ip_banned WHERE ip = $1::inet")
        .bind(ip)
        .fetch_optional(pool)
        .await?;
    Ok(row.is_some())
}

/// Inserts a minimal character owned by `account_id`.
async fn insert_character(pool: &PgPool, account_id: i32, name: &str) -> Result<()> {
    sqlx::query(
        "INSERT INTO vanilla.character \
         (account_id, name, race, class, gender, skin, face, hair_style, hair_color, facial_hair, \
          level, map, zone, position_x, position_y, position_z, orientation) \
         VALUES ($1, $2, 1, 1, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0)",
    )
    .bind(account_id)
    .bind(name)
    .execute(pool)
    .await
    .context("inserting test character")?;
    Ok(())
}

/// Removes a test account by name (best-effort cleanup).
async fn cleanup_account(pool: &PgPool, name: &str) {
    let _ = sqlx::query("DELETE FROM realm.account WHERE lower(username) = lower($1)")
        .bind(name)
        .execute(pool)
        .await;
}

#[tokio::test]
#[ignore = "requires the full dev Postgres (realm + vanilla schemas)"]
async fn wipe_bots_removes_only_bot_accounts() -> Result<()> {
    let pool = dev_pool().await?;
    let mut client = start_server(pool.clone()).await?;
    let suffix = unique_suffix();
    let human = format!("h{suffix}");
    let bot = format!("b{suffix}");

    // A real player account (default kind — never 'bot') and a bot account (kind='bot', the same
    // creation path the world's random-bot factory uses).
    client
        .create_account(CreateAccountRequest {
            name: human.clone(),
            password: PASSWORD.to_owned(),
            email: String::new(),
        })
        .await?;
    auth::create_account(&pool, &bot, PASSWORD, auth::AccountKind::Bot)
        .await
        .context("creating the bot account")?;

    let bot_before: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM realm.account WHERE kind = 'bot' AND lower(username) = lower($1)",
    )
    .bind(&bot)
    .fetch_one(&pool)
    .await?;
    assert_eq!(bot_before, 1, "bot account created");

    // Wipe every bot.
    let resp = client.wipe_bots(WipeBotsRequest {}).await?.into_inner();
    assert!(resp.accounts_deleted >= 1, "at least our bot was deleted");

    // The bot account is gone; the real player account is untouched (the kind='bot' safety filter).
    let bot_after: i64 =
        sqlx::query_scalar("SELECT count(*) FROM realm.account WHERE lower(username) = lower($1)")
            .bind(&bot)
            .fetch_one(&pool)
            .await?;
    assert_eq!(bot_after, 0, "bot account wiped");
    let human_after: i64 =
        sqlx::query_scalar("SELECT count(*) FROM realm.account WHERE lower(username) = lower($1)")
            .bind(&human)
            .fetch_one(&pool)
            .await?;
    assert_eq!(human_after, 1, "real player account survived the wipe");

    cleanup_account(&pool, &human).await;
    Ok(())
}

/// Inserts a realm and returns its id, so the download tests have something to hang rows off.
async fn insert_realm(pool: &PgPool, name: &str) -> Result<i32> {
    let (id,): (i32,) = sqlx::query_as(
        "INSERT INTO realm.list (name, address, port, client_builds) \
         VALUES ($1, '127.0.0.1', 8085, $2) RETURNING id",
    )
    .bind(name)
    .bind(vec![5875_i32])
    .fetch_one(pool)
    .await
    .context("inserting test realm")?;
    Ok(id)
}

/// A `CreateDownloadRequest` for `realm` (or site-wide when `None`) with sane defaults.
fn download_request(realm_id: Option<i32>, label: &str, sort_order: i32) -> CreateDownloadRequest {
    CreateDownloadRequest {
        realm_id,
        label: label.to_owned(),
        url: format!("https://example.com/{label}.zip"),
        kind: DownloadKind::Client.into(),
        platform: DownloadPlatform::Windows.into(),
        note: String::new(),
        sort_order,
    }
}

#[tokio::test]
#[ignore = "requires a running Postgres (docker-compose)"]
async fn a_realm_lists_its_downloads_in_sort_order() -> Result<()> {
    // Arrange
    let pool = dev_pool().await?;
    let mut client = start_server(pool.clone()).await?;
    let realm_name = format!("itdl{}", unique_suffix());
    let realm_id = insert_realm(&pool, &realm_name).await?;

    // Act — inserted back-to-front, so the ordering cannot come from insertion order.
    client
        .create_download(download_request(Some(realm_id), "second", 20))
        .await?;
    client
        .create_download(download_request(Some(realm_id), "first", 10))
        .await?;
    let downloads = client
        .list_downloads(ListDownloadsRequest {
            realm_id: Some(realm_id),
        })
        .await?
        .into_inner()
        .downloads;

    // Assert
    let labels: Vec<&str> = downloads.iter().map(|d| d.label.as_str()).collect();
    assert_eq!(labels, ["first", "second"]);

    sqlx::query("DELETE FROM realm.list WHERE id = $1")
        .bind(realm_id)
        .execute(&pool)
        .await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires a running Postgres (docker-compose)"]
async fn a_site_wide_download_belongs_to_no_realm() -> Result<()> {
    // Arrange
    let pool = dev_pool().await?;
    let mut client = start_server(pool.clone()).await?;
    let label = format!("addons{}", unique_suffix());

    // Act
    let created = client
        .create_download(download_request(None, &label, 0))
        .await?
        .into_inner();
    let site_wide = client
        .list_downloads(ListDownloadsRequest { realm_id: Some(0) })
        .await?
        .into_inner()
        .downloads;

    // Assert
    assert_eq!(created.realm_id, None, "site-wide rows carry no realm id");
    assert!(site_wide.iter().any(|d| d.label == label));

    client
        .delete_download(DeleteDownloadRequest { id: created.id })
        .await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires a running Postgres (docker-compose)"]
async fn deleting_a_realm_takes_its_downloads_with_it() -> Result<()> {
    // Arrange
    let pool = dev_pool().await?;
    let mut client = start_server(pool.clone()).await?;
    let realm_name = format!("itdl{}", unique_suffix());
    let realm_id = insert_realm(&pool, &realm_name).await?;
    client
        .create_download(download_request(Some(realm_id), "client", 0))
        .await?;

    // Act
    sqlx::query("DELETE FROM realm.list WHERE id = $1")
        .bind(realm_id)
        .execute(&pool)
        .await?;

    // Assert
    let left = client
        .list_downloads(ListDownloadsRequest {
            realm_id: Some(realm_id),
        })
        .await?
        .into_inner()
        .downloads;
    assert!(left.is_empty(), "the FK cascade should remove them");
    Ok(())
}

#[tokio::test]
#[ignore = "requires a running Postgres (docker-compose)"]
async fn reordering_rewrites_the_whole_scope() -> Result<()> {
    // Arrange
    let pool = dev_pool().await?;
    let mut client = start_server(pool.clone()).await?;
    let realm_name = format!("itdl{}", unique_suffix());
    let realm_id = insert_realm(&pool, &realm_name).await?;
    let first = client
        .create_download(download_request(Some(realm_id), "first", 10))
        .await?
        .into_inner();
    let second = client
        .create_download(download_request(Some(realm_id), "second", 20))
        .await?
        .into_inner();

    // Act
    let reordered = client
        .reorder_downloads(ReorderDownloadsRequest {
            realm_id,
            ids: vec![second.id, first.id],
        })
        .await?
        .into_inner()
        .downloads;

    // Assert
    let labels: Vec<&str> = reordered.iter().map(|d| d.label.as_str()).collect();
    assert_eq!(labels, ["second", "first"]);

    sqlx::query("DELETE FROM realm.list WHERE id = $1")
        .bind(realm_id)
        .execute(&pool)
        .await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires a running Postgres (docker-compose)"]
async fn a_partial_reorder_is_refused() -> Result<()> {
    // Arrange
    let pool = dev_pool().await?;
    let mut client = start_server(pool.clone()).await?;
    let realm_name = format!("itdl{}", unique_suffix());
    let realm_id = insert_realm(&pool, &realm_name).await?;
    let first = client
        .create_download(download_request(Some(realm_id), "first", 10))
        .await?
        .into_inner();
    client
        .create_download(download_request(Some(realm_id), "second", 20))
        .await?;

    // Act — only one of the scope's two ids.
    let refused = client
        .reorder_downloads(ReorderDownloadsRequest {
            realm_id,
            ids: vec![first.id],
        })
        .await
        .expect_err("a partial id list leaves the omitted rows on colliding sort_orders");

    // Assert
    assert_eq!(refused.code(), Code::InvalidArgument);

    sqlx::query("DELETE FROM realm.list WHERE id = $1")
        .bind(realm_id)
        .execute(&pool)
        .await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires a running Postgres (docker-compose)"]
async fn a_scriptable_download_url_is_refused() -> Result<()> {
    // Arrange
    let pool = dev_pool().await?;
    let mut client = start_server(pool.clone()).await?;
    let request = CreateDownloadRequest {
        url: "javascript:alert(1)".to_owned(),
        ..download_request(None, "evil", 0)
    };

    // Act
    let refused = client
        .create_download(request)
        .await
        .expect_err("a javascript: url would execute in the portal's href");

    // Assert
    assert_eq!(refused.code(), Code::InvalidArgument);
    Ok(())
}

#[tokio::test]
#[ignore = "requires a running Postgres (docker-compose)"]
async fn a_download_for_an_unknown_realm_is_refused() -> Result<()> {
    // Arrange
    let pool = dev_pool().await?;
    let mut client = start_server(pool.clone()).await?;

    // Act
    let refused = client
        .create_download(download_request(Some(i32::MAX), "orphan", 0))
        .await
        .expect_err("no realm has that id");

    // Assert
    assert_eq!(refused.code(), Code::NotFound);
    Ok(())
}

/// Inserts a character owned by `account_id` with an explicit last logout, soft-deleted when
/// `deleted` (the `CharDelete.Method = 1` marker).
async fn insert_played_character(
    pool: &PgPool,
    account_id: i32,
    name: &str,
    logout_time: i64,
    deleted: bool,
) -> Result<()> {
    insert_character(pool, account_id, name).await?;
    sqlx::query(
        "UPDATE vanilla.character SET logout_time = $2, \
         delete_date = CASE WHEN $3 THEN extract(epoch FROM now())::bigint END \
         WHERE name = $1",
    )
    .bind(name)
    .bind(logout_time)
    .bind(deleted)
    .execute(pool)
    .await
    .context("setting the test character's logout/delete state")?;
    Ok(())
}

/// Creates a player account through the RPC and returns its id; `last_login_ago` (seconds before
/// now) sets the account's last login, `None` leaves it never-logged-in.
async fn player_account(
    client: &mut AdminServiceClient<Channel>,
    pool: &PgPool,
    name: &str,
    last_login_ago: Option<i32>,
) -> Result<i32> {
    let account = client
        .create_account(CreateAccountRequest {
            name: name.to_owned(),
            password: PASSWORD.to_owned(),
            email: String::new(),
        })
        .await?
        .into_inner();
    if let Some(ago) = last_login_ago {
        sqlx::query(
            "UPDATE realm.account SET last_login = now() - make_interval(secs => $2) WHERE id = $1",
        )
        .bind(account.id)
        .bind(f64::from(ago))
        .execute(pool)
        .await?;
    }
    Ok(account.id)
}

/// Removes a test account and its characters (best-effort cleanup).
async fn cleanup_account_and_characters(client: &mut AdminServiceClient<Channel>, name: &str) {
    let _ = client
        .delete_account(DeleteAccountRequest {
            name: name.to_owned(),
            force: true,
        })
        .await;
}

/// The (username, character name) pairs of `rows` that belong to `ours`, in server order.
fn our_rows(rows: &[AccountActivity], ours: &[&str]) -> Vec<(String, Option<String>)> {
    rows.iter()
        .filter(|row| ours.contains(&row.username.as_str()))
        .map(|row| {
            (
                row.username.clone(),
                row.character.as_ref().map(|c| c.name.clone()),
            )
        })
        .collect()
}

#[tokio::test]
#[ignore = "requires the full dev Postgres (realm + vanilla schemas)"]
async fn account_list_shows_players_newest_first_without_bots_or_deleted_characters() -> Result<()>
{
    // Arrange — two played accounts (one an hour staler), one never-used account, one bot.
    let pool = dev_pool().await?;
    let mut client = start_server(pool.clone()).await?;
    let suffix = unique_suffix();
    let (fresh, stale, unused, bot) = (
        format!("lf{suffix}"),
        format!("ls{suffix}"),
        format!("lu{suffix}"),
        format!("lb{suffix}"),
    );
    let fresh_id = player_account(&mut client, &pool, &fresh, Some(0)).await?;
    let stale_id = player_account(&mut client, &pool, &stale, Some(3_600)).await?;
    player_account(&mut client, &pool, &unused, None).await?;
    let bot_id = auth::create_account(&pool, &bot, PASSWORD, auth::AccountKind::Bot)
        .await
        .context("creating the bot account")?;
    let bot_id = i32::try_from(bot_id)?;
    insert_played_character(&pool, fresh_id, &format!("Cf{suffix}"), 300, false).await?;
    insert_played_character(&pool, stale_id, &format!("Ca{suffix}"), 100, false).await?;
    insert_played_character(&pool, stale_id, &format!("Cb{suffix}"), 200, false).await?;
    insert_played_character(&pool, stale_id, &format!("Cd{suffix}"), 400, true).await?;
    insert_played_character(&pool, bot_id, &format!("Cz{suffix}"), 500, false).await?;
    let ours = [
        fresh.as_str(),
        stale.as_str(),
        unused.as_str(),
        bot.as_str(),
    ];

    // Act
    let players = client
        .list_account_activity(ListAccountActivityRequest::default())
        .await?
        .into_inner()
        .rows;

    // Assert — newest login first, each account's characters by latest logout, the deleted
    // character and the bot left out, and the character-less account listed once, last.
    assert_eq!(
        our_rows(&players, &ours),
        [
            (fresh.clone(), Some(format!("Cf{suffix}"))),
            (stale.clone(), Some(format!("Cb{suffix}"))),
            (stale.clone(), Some(format!("Ca{suffix}"))),
            (unused.clone(), None),
        ]
    );
    let row = players
        .iter()
        .find(|row| row.username == fresh)
        .expect("the fresh account is listed");
    assert!(!row.is_bot);
    assert!(
        row.last_login > 0,
        "a logged-in account carries its login time"
    );
    assert_eq!(row.character.as_ref().map(|c| c.logout_time), Some(300));

    for name in [&fresh, &stale, &unused, &bot] {
        cleanup_account_and_characters(&mut client, name).await;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires the full dev Postgres (realm + vanilla schemas)"]
async fn account_list_filters_by_kind_account_and_limit() -> Result<()> {
    // Arrange
    let pool = dev_pool().await?;
    let mut client = start_server(pool.clone()).await?;
    let suffix = unique_suffix();
    let (human, bot) = (format!("kh{suffix}"), format!("kb{suffix}"));
    let human_id = player_account(&mut client, &pool, &human, Some(0)).await?;
    let bot_id = auth::create_account(&pool, &bot, PASSWORD, auth::AccountKind::Bot)
        .await
        .context("creating the bot account")?;
    let bot_id = i32::try_from(bot_id)?;
    insert_played_character(&pool, human_id, &format!("Ka{suffix}"), 100, false).await?;
    insert_played_character(&pool, human_id, &format!("Kb{suffix}"), 200, false).await?;
    insert_played_character(&pool, bot_id, &format!("Kz{suffix}"), 300, false).await?;
    let ours = [human.as_str(), bot.as_str()];
    let list = |account: &str, kind: AccountKindFilter, limit: i32| ListAccountActivityRequest {
        account: account.to_owned(),
        kind: kind.into(),
        limit,
    };

    // Act / Assert — the bot kind lists only bots, marked as such.
    let bots = client
        .list_account_activity(list("", AccountKindFilter::Bot, 0))
        .await?
        .into_inner()
        .rows;
    assert_eq!(
        our_rows(&bots, &ours),
        [(bot.clone(), Some(format!("Kz{suffix}")))]
    );
    assert!(
        bots.iter().all(|row| row.is_bot),
        "the bot filter returns bots only"
    );

    // `all` covers both kinds.
    let everyone = client
        .list_account_activity(list("", AccountKindFilter::All, 0))
        .await?
        .into_inner()
        .rows;
    assert_eq!(our_rows(&everyone, &ours).len(), 3);

    // An account filter (any case) plus a limit keeps that account's newest-logout rows.
    let one = client
        .list_account_activity(list(&human.to_uppercase(), AccountKindFilter::Player, 1))
        .await?
        .into_inner()
        .rows;
    assert_eq!(
        our_rows(&one, &ours),
        [(human.clone(), Some(format!("Kb{suffix}")))]
    );
    assert_eq!(one.len(), 1);

    // An unknown account is NOT_FOUND, and a negative limit is refused.
    let missing = client
        .list_account_activity(list(&format!("zz{suffix}"), AccountKindFilter::All, 0))
        .await
        .expect_err("an unknown account is refused");
    assert_eq!(missing.code(), Code::NotFound);
    let negative = client
        .list_account_activity(list("", AccountKindFilter::Player, -1))
        .await
        .expect_err("a negative limit is refused");
    assert_eq!(negative.code(), Code::InvalidArgument);

    for name in [&human, &bot] {
        cleanup_account_and_characters(&mut client, name).await;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires the full dev Postgres (realm + vanilla schemas)"]
async fn get_account_carries_kind_ban_details_and_every_character() -> Result<()> {
    // Arrange — a played, muted account with a live and a soft-deleted character, banned an hour.
    let pool = dev_pool().await?;
    let mut client = start_server(pool.clone()).await?;
    let suffix = unique_suffix();
    let name = format!("g{suffix}");
    let id = player_account(&mut client, &pool, &name, Some(0)).await?;
    sqlx::query(
        "UPDATE realm.account SET last_ip = '10.1.2.3', failed_logins = 2, locale = 'enUS', \
         mute_until = now() + interval '1 hour' WHERE id = $1",
    )
    .bind(id)
    .execute(&pool)
    .await?;
    insert_played_character(&pool, id, &format!("Gl{suffix}"), 1_000, false).await?;
    insert_played_character(&pool, id, &format!("Gd{suffix}"), 2_000, true).await?;
    client
        .ban_account(BanAccountRequest {
            name: name.clone(),
            reason: "botting".to_owned(),
            duration_secs: 3_600,
            banned_by: "tester".to_owned(),
        })
        .await?;

    // Act
    let account = client
        .get_account(GetAccountRequest { name: name.clone() })
        .await?
        .into_inner();

    // Assert
    assert!(!account.is_bot);
    assert_eq!(account.last_ip, "10.1.2.3");
    assert_eq!(account.failed_logins, 2);
    assert_eq!(account.locale, "enUS");
    assert!(
        account.mute_until > account.last_login,
        "the mute is in the future"
    );
    assert!(account.banned);
    let ban = account.ban.expect("a banned account carries its ban");
    assert_eq!(
        (ban.reason.as_str(), ban.banned_by.as_str()),
        ("botting", "tester")
    );
    assert_eq!(
        ban.expires_at - ban.banned_at,
        3_600,
        "a timed ban keeps its expiry"
    );
    // Live characters first, then the soft-deleted one, marked.
    let characters: Vec<(String, i64, bool)> = account
        .characters
        .iter()
        .map(|c| (c.name.clone(), c.logout_time, c.deleted))
        .collect();
    assert_eq!(
        characters,
        [
            (format!("Gl{suffix}"), 1_000, false),
            (format!("Gd{suffix}"), 2_000, true),
        ]
    );

    // A permanent ban reads expiry 0.
    client
        .ban_account(BanAccountRequest {
            name: name.clone(),
            reason: "for good".to_owned(),
            duration_secs: 0,
            banned_by: "tester".to_owned(),
        })
        .await?;
    let account = client
        .get_account(GetAccountRequest { name: name.clone() })
        .await?
        .into_inner();
    assert_eq!(account.ban.map(|ban| ban.expires_at), Some(0));

    cleanup_account_and_characters(&mut client, &name).await;
    Ok(())
}
