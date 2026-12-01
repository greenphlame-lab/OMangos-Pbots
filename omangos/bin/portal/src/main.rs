#[cfg(feature = "ssr")]
use std::sync::Arc;

#[cfg(feature = "ssr")]
use axum::{
    body::Body as AxumBody,
    extract::{Path, State},
    http::Request,
    response::{IntoResponse, Redirect, Response},
};
#[cfg(feature = "ssr")]
use axum_session::{SameSite, SessionConfig, SessionLayer, SessionStore};
#[cfg(feature = "ssr")]
use axum_session_auth::{AuthConfig, AuthSessionLayer};
#[cfg(feature = "ssr")]
use axum_session_sqlx::SessionPgPool;

#[cfg(feature = "ssr")]
use leptos::prelude::provide_context;

#[cfg(feature = "ssr")]
use leptos_axum::{AxumRouteListing, handle_server_fns_with_context};

#[cfg(feature = "ssr")]
use portal::app::shell;
#[cfg(feature = "ssr")]
use portal::config::{PortalConfig, env_flag};

#[cfg(feature = "ssr")]
pub type DbPool = sqlx::Pool<sqlx::Postgres>;

#[cfg(feature = "ssr")]
use portal::auth::ssr::AuthSession;

#[cfg(feature = "ssr")]
use portal::app::Servers;

#[cfg(feature = "ssr")]
#[derive(Clone, Debug, axum::extract::FromRef)]
pub struct AppState {
    pub leptos_options: leptos::config::LeptosOptions,
    pub db_pool: DbPool,
    pub servers: Servers,
    pub portal_config: PortalConfig,
    routes: Vec<AxumRouteListing>,
}

#[cfg(feature = "ssr")]
#[axum::debug_handler]
async fn server_fn_handler(
    State(app_state): State<AppState>,
    auth_session: AuthSession,
    path: Path<String>,
    request: Request<AxumBody>,
) -> impl IntoResponse {
    tracing::debug!(server_fn = %path.0, "dispatching server function");

    handle_server_fns_with_context(
        move || {
            provide_context(app_state.servers.clone());
            provide_context(auth_session.clone());
            provide_context(app_state.db_pool.clone());
            provide_context(app_state.portal_config.clone());
        },
        request,
    )
    .await
}

#[cfg(feature = "ssr")]
#[axum::debug_handler]
async fn leptos_routes_handler(
    auth_session: AuthSession,
    state: State<AppState>,
    req: Request<AxumBody>,
) -> Response {
    // Server-side auth gate. The `ProtectedRoute` redirects in `app.rs` are driven by client-side
    // router reactivity, which never runs: the portal renders in islands mode, so only islands
    // hydrate — not the `<Router>`. Enforce the redirect policy here, where the session is already
    // loaded, so it works on a plain GET. Keeps logged-in users off the login/register pages and
    // anonymous users off the authenticated pages.
    if let Some(target) = auth_redirect(req.uri().path(), auth_session.current_user.is_some()) {
        return Redirect::to(target).into_response();
    }

    let State(app_state) = state.clone();
    let handler = leptos_axum::render_route_with_context(
        app_state.routes.clone(),
        move || {
            provide_context(auth_session.clone());
            provide_context(app_state.db_pool.clone());
            provide_context(app_state.portal_config.clone());
        },
        move || shell(app_state.leptos_options.clone()),
    );
    handler(state, req).await.into_response()
}

/// Streams every unfixed bug report as a downloadable JSON blob (staff only). The report list page
/// links here from its "Export unfixed" button. Staff-gated in the handler itself — this route is
/// registered outside the leptos handler, so it does not inherit `auth_redirect`'s gate.
#[cfg(feature = "ssr")]
#[axum::debug_handler]
async fn bug_reports_export_handler(
    auth_session: AuthSession,
    State(app_state): State<AppState>,
) -> Response {
    use axum::http::{StatusCode, header};

    let Some(user) = auth_session.current_user else {
        return Redirect::to("/").into_response();
    };
    if user.gmlevel < portal::bug_report::GM_LEVEL {
        return (StatusCode::FORBIDDEN, "Staff only.").into_response();
    }

    match portal::bug_report::export_unfixed_reports(&app_state.db_pool).await {
        Ok(json) => (
            [
                (header::CONTENT_TYPE, "application/json; charset=utf-8"),
                (
                    header::CONTENT_DISPOSITION,
                    "attachment; filename=\"omangos-unfixed-bugs.json\"",
                ),
            ],
            json,
        )
            .into_response(),
        Err(err) => {
            tracing::error!(%err, "bug report export failed");
            (StatusCode::INTERNAL_SERVER_ERROR, "Export failed.").into_response()
        }
    }
}

/// The redirect target for a GET `path`, given whether the requester is authenticated. Mirrors the
/// `ProtectedRoute` conditions in `app.rs`: the login (`/`) and `register` pages are for anonymous
/// users; every other route requires a session. Returns `None` to render `path` normally.
#[cfg(feature = "ssr")]
fn auth_redirect(path: &str, logged_in: bool) -> Option<&'static str> {
    let anonymous_only = matches!(path, "/" | "/register");
    match (logged_in, anonymous_only) {
        (true, true) => Some("/home"),
        (false, false) => Some("/"),
        _ => None,
    }
}

#[cfg(feature = "ssr")]
#[tokio::main]
async fn main() {
    use axum::Router;
    use axum::routing::get;
    use leptos::prelude::*;
    use leptos_axum::{LeptosRoutes, generate_route_list};
    use portal::app::{App, shell};
    use portal::auth::User;
    use sqlx::PgPool;
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

    // Shared with realmd and the world server: stdout logs driven by RUST_LOG (default `info`), text
    // locally or JSON under `LOG_FORMAT=json`. Nothing was emitting before because the portal never
    // installed a subscriber.
    telemetry::init();

    let db_conn_string = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned());

    // Operator-configurable branding / deployment values (PORTAL_* env vars), defaulting to "MaNGOS RS".
    let portal_config = PortalConfig::from_env();

    // Put `portal` first on the search path so the session store's *unqualified* `sessions` table
    // lands there (axum_session_sqlx's setup can't handle a schema-qualified name). The game tables
    // the portal reads are always schema-qualified (realm.*), so they are unaffected.
    let connect_options: PgConnectOptions = db_conn_string
        .parse::<PgConnectOptions>()
        .expect("invalid DATABASE_URL")
        .options([("search_path", "portal,public")]);

    let db_pool = PgPoolOptions::new()
        .max_connections(5)
        .connect_with(connect_options)
        .await
        .expect("couldn't connect to DB");

    // The portal owns the `portal` schema (its session table lives there). realmd's migration
    // normally creates it; create it defensively so the session store never races a fresh DB.
    sqlx::query("CREATE SCHEMA IF NOT EXISTS portal")
        .execute(&db_pool)
        .await
        .expect("couldn't ensure the portal schema");

    // Auth section. With `portal` on the search path, the unqualified `sessions` table lands there.
    //
    // Harden the auth cookie: `SameSite=Lax` blocks the cookie on cross-site requests (CSRF
    // mitigation) while still allowing top-level navigations, and `Secure` keeps it off plaintext
    // HTTP. `Secure` is env-gated (`PORTAL_SECURE_COOKIES`/`PORTAL_HTTPS`, default off) so local
    // http dev still receives the cookie; production deployments behind TLS should set the flag.
    let secure_cookies = env_flag("PORTAL_SECURE_COOKIES") || env_flag("PORTAL_HTTPS");
    let session_config = SessionConfig::default()
        .with_table_name("sessions")
        .with_cookie_same_site(SameSite::Lax)
        .with_secure(secure_cookies);
    let auth_config = AuthConfig::<u32>::default();
    let session_store = SessionStore::<SessionPgPool>::new(
        Some(SessionPgPool::from(db_pool.clone())),
        session_config,
    )
    .await
    .expect("failed to initialize the session store");

    let conf = get_configuration(None).expect("invalid leptos configuration");
    let addr = conf.leptos_options.site_addr;
    let leptos_options = conf.leptos_options;

    let routes = generate_route_list(App);

    let servers: Servers = Arc::default();

    let thread_servers = servers.clone();
    let thread_db_pool = db_pool.clone();
    let account_server = portal_config.account_server.clone();
    tokio::spawn(async move {
        use std::time::Duration;
        loop {
            server_check(&thread_servers, &thread_db_pool, account_server.as_deref()).await;

            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    });

    let state = AppState {
        db_pool: db_pool.clone(),
        servers,
        portal_config,
        leptos_options,
        routes: routes.clone(),
    };

    let app = Router::new()
        .route(
            "/api/{*fn_name}",
            get(server_fn_handler).post(server_fn_handler),
        )
        .route("/admin/bugreports/export", get(bug_reports_export_handler))
        .leptos_routes_with_handler(routes, get(leptos_routes_handler))
        .fallback(leptos_axum::file_and_error_handler::<AppState, _>(shell))
        .layer(
            AuthSessionLayer::<User, u32, SessionPgPool, PgPool>::new(Some(db_pool.clone()))
                .with_config(auth_config),
        )
        .layer(SessionLayer::new(session_store))
        // Outermost layer: one access-log line per request (method, URI, status, latency). Being last
        // in the chain makes it the outermost wrapper, so the timing covers the session/auth layers
        // too. INFO so it shows under the default filter; quiet it with e.g. `RUST_LOG=tower_http=warn`.
        .layer(
            tower_http::trace::TraceLayer::new_for_http()
                .make_span_with(
                    tower_http::trace::DefaultMakeSpan::new().level(tracing::Level::INFO),
                )
                .on_response(
                    tower_http::trace::DefaultOnResponse::new()
                        .level(tracing::Level::INFO)
                        .latency_unit(tower_http::LatencyUnit::Millis),
                ),
        )
        .with_state(state);

    // run our app with hyper
    // `axum::Server` is a re-export of `hyper::Server`
    tracing::info!(%addr, "portal listening");
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .expect("failed to bind the site address");
    axum::serve(listener, app.into_make_service())
        .await
        .expect("axum server error");
}

/// One realm row from `realm.list`, for the server-status panel.
#[cfg(feature = "ssr")]
#[derive(Debug, sqlx::FromRow)]
struct RealmRow {
    name: String,
    address: String,
    port: i32,
}

/// Returns whether a TCP connection to `address` succeeds within one second.
#[cfg(feature = "ssr")]
async fn check_connection(address: &str) -> bool {
    use std::time::Duration;

    matches!(
        tokio::time::timeout(
            Duration::from_secs(1),
            tokio::net::TcpStream::connect(address)
        )
        .await,
        Ok(Ok(_))
    )
}

/// Refreshes the cached online/offline status of the account server (if configured) and every realm.
#[cfg(feature = "ssr")]
async fn server_check(servers: &Servers, pool: &DbPool, account_server: Option<&str>) {
    let db_servers: Vec<RealmRow> =
        match sqlx::query_as("SELECT name, address, port FROM realm.list")
            .fetch_all(pool)
            .await
        {
            Ok(rows) => rows,
            Err(err) => {
                tracing::error!(%err, "failed to query the realm list for status");
                return;
            }
        };

    let mut result = Vec::new();
    if let Some(account_server) = account_server {
        result.push((
            "Account Server".to_string(),
            check_connection(account_server).await,
        ));
    }
    for server in db_servers {
        let online = check_connection(&format!("{}:{}", server.address, server.port)).await;
        result.push((server.name, online));
    }
    result.sort_by(|a, b| a.0.cmp(&b.0));

    // Log status transitions so the otherwise-silent 5s poll leaves a trail. Snapshot the previous
    // online flags, then diff: a first observation logs the baseline once, a flip logs the change.
    let previous: std::collections::HashMap<String, bool> = servers
        .read()
        .await
        .iter()
        .map(|(name, online)| (name.clone(), *online))
        .collect();
    for (name, online) in &result {
        match previous.get(name) {
            None => tracing::info!(server = %name, online, "server status observed"),
            Some(prev) if prev != online => {
                if *online {
                    tracing::info!(server = %name, "server came online");
                } else {
                    tracing::warn!(server = %name, "server went offline");
                }
            }
            _ => {}
        }
    }

    *servers.write().await = result;
}

#[cfg(not(feature = "ssr"))]
pub fn main() {
    // No client-side main: the WASM entry point is `hydrate()` in lib.rs.
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::auth_redirect;

    #[test]
    fn logged_in_user_is_sent_from_login_to_home() {
        assert_eq!(auth_redirect("/", true), Some("/home"));
        assert_eq!(auth_redirect("/register", true), Some("/home"));
    }

    #[test]
    fn anonymous_user_is_sent_from_protected_pages_to_login() {
        assert_eq!(auth_redirect("/home", false), Some("/"));
        assert_eq!(auth_redirect("/settings", false), Some("/"));
        assert_eq!(auth_redirect("/tickets", false), Some("/"));
        assert_eq!(auth_redirect("/tickets/42", false), Some("/"));
    }

    #[test]
    fn requests_that_match_the_session_state_render_normally() {
        // Anonymous user on the public pages, logged-in user on the authenticated pages.
        assert_eq!(auth_redirect("/", false), None);
        assert_eq!(auth_redirect("/register", false), None);
        assert_eq!(auth_redirect("/home", true), None);
        assert_eq!(auth_redirect("/tickets/42", true), None);
    }
}
