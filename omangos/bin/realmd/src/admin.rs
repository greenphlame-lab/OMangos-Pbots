//! The gRPC admin endpoint realmd serves for the server-maintainer control plane: account
//! administration (CRUD, ban/lock) and realm (world-server) discovery. The wire contract lives in
//! the shared [`admin_proto`] crate; the SQL operations live in [`db`].
//!
//! Bound to loopback by default (see [`crate::config::RealmdConfig::grpc_bind`]); there is no
//! transport authentication yet, so a non-loopback bind must add a bearer-token interceptor first.
//! Every RPC names its subject explicitly — the caller has no session or selection. See ADR 0010.

mod db;

#[cfg(test)]
mod tests;

use std::future::Future;
use std::net::SocketAddr;

use admin_proto::v1::admin_service_server::{AdminService, AdminServiceServer};
use admin_proto::v1::{
    Account, AccountActivity, AccountBan, AccountKindFilter, ActivityCharacter, BanAccountRequest,
    BanIpRequest, BanIpResponse, Character, CreateAccountRequest, CreateDownloadRequest,
    CreateRealmRequest, DeleteAccountRequest, DeleteAccountResponse, DeleteDownloadRequest,
    DeleteDownloadResponse, DeleteRealmRequest, DeleteRealmResponse, Download, DownloadKind,
    DownloadPlatform, GetAccountRequest, GetRegistrationStatusRequest, ListAccountActivityRequest,
    ListAccountActivityResponse, ListAccountsRequest, ListAccountsResponse, ListCharactersRequest,
    ListCharactersResponse, ListDownloadsRequest, ListDownloadsResponse, ListRealmsRequest,
    ListRealmsResponse, LockAccountRequest, PingRequest, PingResponse, Realm, RealmCharacterCount,
    RegistrationStatus, ReorderDownloadsRequest, SetExpansionRequest, SetGmLevelRequest,
    SetPasswordRequest, SetRegistrationOpenRequest, UnbanAccountRequest, UnbanIpRequest,
    UnlockAccountRequest, UpdateDownloadRequest, UpdateRealmRequest, WipeBotsRequest,
    WipeBotsResponse,
};
use anyhow::{Context, Result};
use sqlx::PgPool;
use tonic::transport::Server;
use tonic::{Request, Response, Status};

/// An account-administration failure, mapped uniformly to a [`tonic::Status`]. Mirrors the C++
/// `AccountOpResult` outcomes.
#[derive(Debug, thiserror::Error)]
pub enum AdminError {
    /// The account name is already taken (`AOR_NAME_ALREADY_EXIST`).
    #[error("account already exists")]
    AccountExists,
    /// No account matched the subject (`AOR_NAME_NOT_EXIST`).
    #[error("account not found")]
    AccountNotFound,
    /// A name/password/IP failed validation (`AOR_NAME_TOO_LONG` / `AOR_PASS_TOO_LONG` / malformed).
    #[error("{0}")]
    InvalidArgument(String),
    /// A non-forced delete of an account that still owns characters.
    #[error("account still owns characters; pass force to delete them too")]
    HasCharacters,
    /// The realm name is already taken (unique violation on `realm.list.name`).
    #[error("realm already exists")]
    RealmExists,
    /// No realm matched the subject id.
    #[error("realm not found")]
    RealmNotFound,
    /// No download matched the subject id.
    #[error("download not found")]
    DownloadNotFound,
    /// Any database failure (`AOR_DB_INTERNAL_ERROR`); details are logged, not returned.
    #[error("database error")]
    Db(#[from] sqlx::Error),
}

impl From<auth::InvalidCredentialString> for AdminError {
    fn from(_: auth::InvalidCredentialString) -> Self {
        Self::InvalidArgument("name or password is empty or has unsupported characters".to_owned())
    }
}

impl From<AdminError> for Status {
    fn from(error: AdminError) -> Self {
        match error {
            AdminError::AccountExists | AdminError::RealmExists => {
                Self::already_exists(error.to_string())
            }
            AdminError::AccountNotFound
            | AdminError::RealmNotFound
            | AdminError::DownloadNotFound => Self::not_found(error.to_string()),
            AdminError::InvalidArgument(_) => Self::invalid_argument(error.to_string()),
            AdminError::HasCharacters => Self::failed_precondition(error.to_string()),
            AdminError::Db(err) => {
                tracing::error!(?err, "admin database error");
                Self::internal("database error")
            }
        }
    }
}

impl From<db::RealmInfo> for Realm {
    fn from(info: db::RealmInfo) -> Self {
        Self {
            id: info.id,
            name: info.name,
            address: info.address,
            port: info.port,
            realm_type: info.realm_type,
            flags: info.flags,
            client_builds: info.client_builds,
            grpc_port: info.grpc_port,
        }
    }
}

impl From<CreateRealmRequest> for db::RealmInput {
    fn from(req: CreateRealmRequest) -> Self {
        Self {
            name: req.name,
            address: req.address,
            port: req.port,
            realm_type: req.realm_type,
            flags: req.flags,
            client_builds: req.client_builds,
            grpc_port: req.grpc_port,
        }
    }
}

impl From<UpdateRealmRequest> for db::RealmInput {
    fn from(req: UpdateRealmRequest) -> Self {
        Self {
            name: req.name,
            address: req.address,
            port: req.port,
            realm_type: req.realm_type,
            flags: req.flags,
            client_builds: req.client_builds,
            grpc_port: req.grpc_port,
        }
    }
}

impl From<db::DownloadKind> for DownloadKind {
    fn from(kind: db::DownloadKind) -> Self {
        match kind {
            db::DownloadKind::Client => Self::Client,
            db::DownloadKind::Addons => Self::Addons,
            db::DownloadKind::Tools => Self::Tools,
            db::DownloadKind::Patch => Self::Patch,
        }
    }
}

impl From<DownloadKind> for db::DownloadKind {
    fn from(kind: DownloadKind) -> Self {
        match kind {
            DownloadKind::Client => Self::Client,
            DownloadKind::Addons => Self::Addons,
            DownloadKind::Tools => Self::Tools,
            DownloadKind::Patch => Self::Patch,
        }
    }
}

impl From<db::DownloadPlatform> for DownloadPlatform {
    fn from(platform: db::DownloadPlatform) -> Self {
        match platform {
            db::DownloadPlatform::Any => Self::Any,
            db::DownloadPlatform::Windows => Self::Windows,
            db::DownloadPlatform::Macos => Self::Macos,
            db::DownloadPlatform::Linux => Self::Linux,
        }
    }
}

impl From<DownloadPlatform> for db::DownloadPlatform {
    fn from(platform: DownloadPlatform) -> Self {
        match platform {
            DownloadPlatform::Any => Self::Any,
            DownloadPlatform::Windows => Self::Windows,
            DownloadPlatform::Macos => Self::Macos,
            DownloadPlatform::Linux => Self::Linux,
        }
    }
}

impl From<db::DownloadInfo> for Download {
    fn from(info: db::DownloadInfo) -> Self {
        Self {
            id: info.id,
            realm_id: info.realm_id,
            label: info.label,
            url: info.url,
            kind: DownloadKind::from(info.kind).into(),
            platform: DownloadPlatform::from(info.platform).into(),
            note: info.note,
            sort_order: info.sort_order,
        }
    }
}

impl From<CreateDownloadRequest> for db::DownloadInput {
    fn from(req: CreateDownloadRequest) -> Self {
        // `kind()`/`platform()` are prost's checked accessors: an enum number this build does not
        // know decodes to the zero variant rather than failing the whole request.
        let (kind, platform) = (req.kind(), req.platform());
        Self {
            realm_id: req.realm_id,
            label: req.label,
            url: req.url,
            kind: kind.into(),
            platform: platform.into(),
            note: req.note,
            sort_order: req.sort_order,
        }
    }
}

impl From<UpdateDownloadRequest> for db::DownloadInput {
    fn from(req: UpdateDownloadRequest) -> Self {
        let (kind, platform) = (req.kind(), req.platform());
        Self {
            realm_id: req.realm_id,
            label: req.label,
            url: req.url,
            kind: kind.into(),
            platform: platform.into(),
            note: req.note,
            sort_order: req.sort_order,
        }
    }
}

impl From<db::AccountInfo> for Account {
    fn from(info: db::AccountInfo) -> Self {
        Self {
            id: info.id,
            username: info.username,
            email: info.email,
            security_level: info.security_level,
            expansion: info.expansion,
            locked: info.locked,
            locked_ip: info.locked_ip,
            banned: info.banned,
            last_login: info.last_login,
            created_at: info.created_at,
            is_bot: info.is_bot,
            last_ip: info.last_ip,
            failed_logins: info.failed_logins,
            mute_until: info.mute_until,
            locale: info.locale,
            ban: info.ban.map(|ban| AccountBan {
                reason: ban.reason,
                banned_by: ban.banned_by,
                banned_at: ban.banned_at,
                expires_at: ban.expires_at,
            }),
            characters: info
                .characters
                .into_iter()
                .map(ActivityCharacter::from)
                .collect(),
            character_counts: info
                .character_counts
                .into_iter()
                .map(|count| RealmCharacterCount {
                    realm_id: count.realm_id,
                    realm_name: count.realm_name,
                    count: count.count,
                })
                .collect(),
        }
    }
}

impl From<db::CharacterActivity> for ActivityCharacter {
    fn from(character: db::CharacterActivity) -> Self {
        Self {
            name: character.name,
            level: character.level,
            race: character.race,
            class: character.class,
            logout_time: character.logout_time,
            deleted: character.deleted,
        }
    }
}

impl From<AccountKindFilter> for db::KindFilter {
    fn from(kind: AccountKindFilter) -> Self {
        match kind {
            AccountKindFilter::Player => Self::Player,
            AccountKindFilter::Bot => Self::Bot,
            AccountKindFilter::All => Self::All,
        }
    }
}

/// The realmd gRPC admin service. Holds the shared Postgres pool (the same `realm`-schema database
/// realmd authenticates against).
pub struct AdminServer {
    pool: PgPool,
}

impl AdminServer {
    /// Re-reads an account after a mutation so the RPC returns its fresh state.
    async fn account(&self, name: &str) -> Result<Response<Account>, Status> {
        Ok(Response::new(
            db::get_account(&self.pool, name).await?.into(),
        ))
    }
}

#[tonic::async_trait]
impl AdminService for AdminServer {
    async fn ping(&self, _request: Request<PingRequest>) -> Result<Response<PingResponse>, Status> {
        Ok(Response::new(PingResponse {
            server: "realmd".to_owned(),
        }))
    }

    async fn create_account(
        &self,
        request: Request<CreateAccountRequest>,
    ) -> Result<Response<Account>, Status> {
        let req = request.into_inner();
        let account = db::create_account(&self.pool, &req.name, &req.password, &req.email).await?;
        Ok(Response::new(account.into()))
    }

    async fn delete_account(
        &self,
        request: Request<DeleteAccountRequest>,
    ) -> Result<Response<DeleteAccountResponse>, Status> {
        let req = request.into_inner();
        db::delete_account(&self.pool, &req.name, req.force).await?;
        Ok(Response::new(DeleteAccountResponse {}))
    }

    async fn wipe_bots(
        &self,
        _request: Request<WipeBotsRequest>,
    ) -> Result<Response<WipeBotsResponse>, Status> {
        let (accounts_deleted, characters_deleted, registry_rows_deleted) =
            db::wipe_bots(&self.pool).await?;
        Ok(Response::new(WipeBotsResponse {
            accounts_deleted,
            characters_deleted,
            registry_rows_deleted,
        }))
    }

    async fn get_account(
        &self,
        request: Request<GetAccountRequest>,
    ) -> Result<Response<Account>, Status> {
        self.account(&request.into_inner().name).await
    }

    async fn set_password(
        &self,
        request: Request<SetPasswordRequest>,
    ) -> Result<Response<Account>, Status> {
        let req = request.into_inner();
        db::set_password(&self.pool, &req.name, &req.new_password).await?;
        self.account(&req.name).await
    }

    async fn set_gm_level(
        &self,
        request: Request<SetGmLevelRequest>,
    ) -> Result<Response<Account>, Status> {
        let req = request.into_inner();
        db::set_gm_level(&self.pool, &req.name, req.level).await?;
        self.account(&req.name).await
    }

    async fn set_expansion(
        &self,
        request: Request<SetExpansionRequest>,
    ) -> Result<Response<Account>, Status> {
        let req = request.into_inner();
        db::set_expansion(&self.pool, &req.name, req.expansion).await?;
        self.account(&req.name).await
    }

    async fn lock_account(
        &self,
        request: Request<LockAccountRequest>,
    ) -> Result<Response<Account>, Status> {
        let req = request.into_inner();
        db::lock_account(&self.pool, &req.name, &req.locked_ip).await?;
        self.account(&req.name).await
    }

    async fn unlock_account(
        &self,
        request: Request<UnlockAccountRequest>,
    ) -> Result<Response<Account>, Status> {
        let req = request.into_inner();
        db::unlock_account(&self.pool, &req.name).await?;
        self.account(&req.name).await
    }

    async fn ban_account(
        &self,
        request: Request<BanAccountRequest>,
    ) -> Result<Response<Account>, Status> {
        let req = request.into_inner();
        db::ban_account(
            &self.pool,
            &req.name,
            &req.reason,
            req.duration_secs,
            &req.banned_by,
        )
        .await?;
        self.account(&req.name).await
    }

    async fn unban_account(
        &self,
        request: Request<UnbanAccountRequest>,
    ) -> Result<Response<Account>, Status> {
        let req = request.into_inner();
        db::unban_account(&self.pool, &req.name, &req.unbanned_by).await?;
        self.account(&req.name).await
    }

    async fn ban_ip(
        &self,
        request: Request<BanIpRequest>,
    ) -> Result<Response<BanIpResponse>, Status> {
        let req = request.into_inner();
        db::ban_ip(
            &self.pool,
            &req.ip,
            &req.reason,
            req.duration_secs,
            &req.banned_by,
        )
        .await?;
        Ok(Response::new(BanIpResponse {}))
    }

    async fn unban_ip(
        &self,
        request: Request<UnbanIpRequest>,
    ) -> Result<Response<BanIpResponse>, Status> {
        db::unban_ip(&self.pool, &request.into_inner().ip).await?;
        Ok(Response::new(BanIpResponse {}))
    }

    async fn list_characters(
        &self,
        request: Request<ListCharactersRequest>,
    ) -> Result<Response<ListCharactersResponse>, Status> {
        let characters = db::list_characters(&self.pool, &request.into_inner().name)
            .await?
            .into_iter()
            .map(|character| Character {
                guid: character.guid,
                name: character.name,
                race: character.race,
                class: character.class,
                gender: character.gender,
                level: character.level,
            })
            .collect();
        Ok(Response::new(ListCharactersResponse { characters }))
    }

    async fn list_account_activity(
        &self,
        request: Request<ListAccountActivityRequest>,
    ) -> Result<Response<ListAccountActivityResponse>, Status> {
        let req = request.into_inner();
        // `kind()` is prost's checked accessor: an unknown number decodes to the zero variant
        // (players only), the safe reading.
        let kind = db::KindFilter::from(req.kind());
        let rows = db::list_account_activity(&self.pool, &req.account, kind, req.limit)
            .await?
            .into_iter()
            .map(|row| AccountActivity {
                username: row.username,
                is_bot: row.is_bot,
                last_login: row.last_login,
                character: row.character.map(ActivityCharacter::from),
            })
            .collect();
        Ok(Response::new(ListAccountActivityResponse { rows }))
    }

    async fn list_realms(
        &self,
        _request: Request<ListRealmsRequest>,
    ) -> Result<Response<ListRealmsResponse>, Status> {
        let realms = db::list_realms(&self.pool)
            .await?
            .into_iter()
            .map(Realm::from)
            .collect();
        Ok(Response::new(ListRealmsResponse { realms }))
    }

    async fn create_realm(
        &self,
        request: Request<CreateRealmRequest>,
    ) -> Result<Response<Realm>, Status> {
        let input = db::RealmInput::from(request.into_inner());
        let realm = db::create_realm(&self.pool, &input).await?;
        Ok(Response::new(realm.into()))
    }

    async fn update_realm(
        &self,
        request: Request<UpdateRealmRequest>,
    ) -> Result<Response<Realm>, Status> {
        let req = request.into_inner();
        let id = req.id;
        let input = db::RealmInput::from(req);
        let realm = db::update_realm(&self.pool, id, &input).await?;
        Ok(Response::new(realm.into()))
    }

    async fn delete_realm(
        &self,
        request: Request<DeleteRealmRequest>,
    ) -> Result<Response<DeleteRealmResponse>, Status> {
        db::delete_realm(&self.pool, request.into_inner().id).await?;
        Ok(Response::new(DeleteRealmResponse {}))
    }

    async fn list_downloads(
        &self,
        request: Request<ListDownloadsRequest>,
    ) -> Result<Response<ListDownloadsResponse>, Status> {
        // Unset = every download; `0` = the site-wide set (which is `realm_id IS NULL` in the table,
        // and which no realm id can collide with because `realm.list.id` is an identity from 1).
        let scope = match request.into_inner().realm_id {
            None => db::DownloadScope::All,
            Some(0) => db::DownloadScope::SiteWide,
            Some(id) => db::DownloadScope::Realm(id),
        };
        let downloads = db::list_downloads(&self.pool, scope)
            .await?
            .into_iter()
            .map(Download::from)
            .collect();
        Ok(Response::new(ListDownloadsResponse { downloads }))
    }

    async fn create_download(
        &self,
        request: Request<CreateDownloadRequest>,
    ) -> Result<Response<Download>, Status> {
        let input = db::DownloadInput::from(request.into_inner());
        let download = db::create_download(&self.pool, &input).await?;
        Ok(Response::new(download.into()))
    }

    async fn update_download(
        &self,
        request: Request<UpdateDownloadRequest>,
    ) -> Result<Response<Download>, Status> {
        let req = request.into_inner();
        let id = req.id;
        let input = db::DownloadInput::from(req);
        let download = db::update_download(&self.pool, id, &input).await?;
        Ok(Response::new(download.into()))
    }

    async fn delete_download(
        &self,
        request: Request<DeleteDownloadRequest>,
    ) -> Result<Response<DeleteDownloadResponse>, Status> {
        db::delete_download(&self.pool, request.into_inner().id).await?;
        Ok(Response::new(DeleteDownloadResponse {}))
    }

    async fn reorder_downloads(
        &self,
        request: Request<ReorderDownloadsRequest>,
    ) -> Result<Response<ListDownloadsResponse>, Status> {
        let req = request.into_inner();
        // `0` is the site-wide set: `realm.list.id` is an identity starting at 1, so it collides
        // with no realm.
        let realm_id = (req.realm_id != 0).then_some(req.realm_id);
        let downloads = db::reorder_downloads(&self.pool, realm_id, &req.ids)
            .await?
            .into_iter()
            .map(Download::from)
            .collect();
        Ok(Response::new(ListDownloadsResponse { downloads }))
    }

    async fn list_accounts(
        &self,
        request: Request<ListAccountsRequest>,
    ) -> Result<Response<ListAccountsResponse>, Status> {
        let req = request.into_inner();
        let usernames = db::list_accounts(&self.pool, &req.prefix, req.limit).await?;
        Ok(Response::new(ListAccountsResponse { usernames }))
    }

    async fn get_registration_status(
        &self,
        _request: Request<GetRegistrationStatusRequest>,
    ) -> Result<Response<RegistrationStatus>, Status> {
        let open = db::registration_open(&self.pool).await?;
        Ok(Response::new(RegistrationStatus { open }))
    }

    async fn set_registration_open(
        &self,
        request: Request<SetRegistrationOpenRequest>,
    ) -> Result<Response<RegistrationStatus>, Status> {
        let open = db::set_registration_open(&self.pool, request.into_inner().open).await?;
        Ok(Response::new(RegistrationStatus { open }))
    }
}

/// Serves the gRPC admin endpoint on `bind` until `shutdown` resolves.
///
/// # Errors
/// Returns an error if `bind` is not a valid `host:port` or the server fails to start.
pub async fn serve(
    bind: &str,
    pool: PgPool,
    shutdown: impl Future<Output = ()> + Send,
) -> Result<()> {
    let addr: SocketAddr = bind
        .parse()
        .with_context(|| format!("parsing gRPC admin bind address {bind}"))?;
    if !addr.ip().is_loopback() {
        tracing::warn!(
            %addr,
            "gRPC admin endpoint bound to a non-loopback address with no authentication \
             — anyone who can reach it can administer accounts"
        );
    }
    tracing::info!(%addr, "gRPC admin endpoint listening");
    Server::builder()
        .add_service(AdminServiceServer::new(AdminServer { pool }))
        .serve_with_shutdown(addr, shutdown)
        .await
        .context("serving gRPC admin endpoint")
}
