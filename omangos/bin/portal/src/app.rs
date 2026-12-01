use std::time::Duration;

#[cfg(feature = "ssr")]
pub type DbPool = sqlx::Pool<sqlx::Postgres>;

/// The cached online/offline status of every realm (plus the optional account server), refreshed by
/// the poller in `main.rs` and read by [`server_list`].
///
/// Declared once and imported by `main.rs`: `use_context` matches it *structurally*, so two
/// independent declarations that drift apart would leave the lookup silently returning `None` and
/// the status card blank.
#[cfg(feature = "ssr")]
pub type Servers = Arc<tokio::sync::RwLock<Vec<(String, bool)>>>;

#[cfg(feature = "ssr")]
use std::sync::Arc;

use leptos::prelude::*;
use leptos_meta::{MetaTags, Stylesheet, Title, provide_meta_context};
use leptos_router::{
    ParamSegment, StaticSegment,
    components::{ProtectedRoute, Router, Routes, RoutingProgress},
    hooks::{use_params_map, use_query_map},
};

use singlestage::{
    Alert, AlertDescription, AlertTitle, Badge, Button, Card, CardContent, CardFooter, CardHeader,
    CardTitle, Input, Item, ItemActions, ItemContent, ItemGroup, ItemMedia, ItemTitle, Label,
    Skeleton, Theme, ThemeProvider, icon,
};

use crate::auth::{Login, Logout, Register, Settings, get_user, registration_open_status};
use crate::bug_report::{
    BUG_PAGE_SIZE, BUG_STATUSES, BugReportDetail, BugReportPage, CLOSED_STATUSES, EditMyBugReport,
    OPEN_STATUSES, REPORT_TYPES, SetBugReportTriage, get_bug_report, list_bug_reports,
};
use crate::config::PortalConfig;
use crate::downloads::{Download, DownloadGroup, kind_sections, list_downloads};
use crate::hire::{CharSummary, HireBot, list_my_characters};
use crate::tickets::{
    AddTicketComment, GM_LEVEL, SetTicketStatus, TICKET_STATUSES, TicketDetail, format_timestamp,
    get_ticket, list_tickets, status_label,
};

#[must_use]
pub fn shell(options: LeptosOptions) -> impl IntoView {
    view! {
        <!DOCTYPE html>
        <html lang="en">
            <head>
                <meta charset="utf-8" />
                <meta name="viewport" content="width=device-width, initial-scale=1" />
                <AutoReload options=options.clone() />
                <HydrationScripts options islands=true />
                <MetaTags />
            </head>
            <body>
                <App />
            </body>
        </html>
    }
}

#[server]
pub async fn server_list() -> Result<Vec<(String, bool)>, ServerFnError> {
    let Some(servers) = use_context::<Servers>() else {
        return Ok(Vec::new());
    };
    Ok(servers.read_owned().await.clone())
}

// `#[component]` generates the props-driven function; `#[must_use]` doesn't apply cleanly to it.
#[expect(clippy::must_use_candidate)]
// The body is one declarative `view!` route tree; splitting it to satisfy the line limit would only
// scatter the routing table across helper components.
#[expect(clippy::too_many_lines)]
#[component]
pub fn App() -> impl IntoView {
    // Provides context that manages stylesheets, titles, meta tags, etc.
    let (is_routing, set_is_routing) = signal(false);

    let login = ServerAction::<Login>::new();
    let register = ServerAction::<Register>::new();
    let logout = ServerAction::<Logout>::new();
    let settings = ServerAction::<Settings>::new();
    let hire = ServerAction::<HireBot>::new();

    let user = Resource::new(
        move || {
            (
                login.version().get(),
                register.version().get(),
                logout.version().get(),
            )
        },
        move |_| get_user(),
    );
    // let theme = RwSignal::new(Theme::dark());

    // Operator-configurable branding (site name + logo), defaulting to "MaNGOS RS".
    let PortalConfig {
        site_name,
        logo_url,
        ..
    } = use_context::<PortalConfig>().unwrap_or_default();

    provide_meta_context();
    view! {
        // injects a stylesheet into the document <head>
        // id=leptos means cargo-leptos will hot-reload this stylesheet
        <Stylesheet id="leptos" href="/pkg/portal.css" />

        // sets the document title
        <Title text=site_name />

        // content for this welcome page
        <ThemeProvider theme=Theme::Amber>
            <ErrorBoundary fallback=move |error| { move || format!("{:#?}", error.get()) }>
                <Router set_is_routing>
                    <div class="w-full m-auto flex items-center justify-center min-h-screen">
                        <main>
                            <img src=logo_url class="w-full sm:w-sm" />
                            <Routes fallback=NotFound>
                                <ProtectedRoute
                                    path=StaticSegment("")
                                    view=move || view! { <StartPage action=login /> }
                                    redirect_path=move || "/home"
                                    condition=move || user.get().map(|r| r.ok().flatten().is_none())
                                />
                                <ProtectedRoute
                                    path=StaticSegment("register")
                                    view=move || view! { <RegisterPage action=register /> }
                                    redirect_path=move || "/home"
                                    condition=move || user.get().map(|r| r.ok().flatten().is_none())
                                />
                                <ProtectedRoute
                                    path=StaticSegment("home")
                                    view=move || {
                                        view! { <HomePage action=logout /> }
                                    }
                                    redirect_path=move || "/"
                                    condition=move || user.get().map(|r| r.ok().flatten().is_some())
                                />
                                <ProtectedRoute
                                    path=StaticSegment("settings")
                                    view=move || view! { <SettingsPage action=settings /> }
                                    redirect_path=move || "/"
                                    condition=move || user.get().map(|r| r.ok().flatten().is_some())
                                />
                                <ProtectedRoute
                                    path=StaticSegment("hire")
                                    view=move || view! { <HirePage action=hire /> }
                                    redirect_path=move || "/"
                                    condition=move || user.get().map(|r| r.ok().flatten().is_some())
                                />
                                <ProtectedRoute
                                    path=StaticSegment("tickets")
                                    view=move || view! { <TicketsPage /> }
                                    redirect_path=move || "/"
                                    condition=move || user.get().map(|r| r.ok().flatten().is_some())
                                />
                                <ProtectedRoute
                                    path=(StaticSegment("tickets"), ParamSegment("id"))
                                    view=move || view! { <TicketDetailPage /> }
                                    redirect_path=move || "/"
                                    condition=move || user.get().map(|r| r.ok().flatten().is_some())
                                />
                                // Staff-only bug-report triage. The condition redirects a non-staff
                                // (or logged-out) user; every server function re-checks server-side.
                                <ProtectedRoute
                                    path=(StaticSegment("admin"), StaticSegment("bugreports"))
                                    view=move || view! { <BugReportsPage /> }
                                    redirect_path=move || "/home"
                                    condition=move || {
                                        user
                                            .get()
                                            .map(|r| {
                                                r.ok()
                                                    .flatten()
                                                    .is_some_and(|u| u.gmlevel >= GM_LEVEL)
                                            })
                                    }
                                />
                                <ProtectedRoute
                                    path=(
                                        StaticSegment("admin"),
                                        StaticSegment("bugreports"),
                                        ParamSegment("id"),
                                    )
                                    view=move || view! { <BugReportDetailPage /> }
                                    redirect_path=move || "/home"
                                    condition=move || {
                                        user
                                            .get()
                                            .map(|r| {
                                                r.ok()
                                                    .flatten()
                                                    .is_some_and(|u| u.gmlevel >= GM_LEVEL)
                                            })
                                    }
                                />
                            </Routes>
                        </main>
                    </div>
                    <div class="w-full sm:w-sm">
                        <RoutingProgress is_routing max_time=Duration::from_millis(250) />
                    </div>
                </Router>
            </ErrorBoundary>
        </ThemeProvider>
    }
}

#[component]
fn NotFound() -> impl IntoView {
    // set an HTTP status code 404
    // this is feature gated because it can only be done during
    // initial server-side rendering
    // if you navigate to the 404 page subsequently, the status
    // code will not be set because there is not a new HTTP request
    // to the server
    #[cfg(feature = "ssr")]
    {
        // this can be done inline because it's synchronous
        // if it were async, we'd use a server function
        let resp = expect_context::<leptos_axum::ResponseOptions>();
        resp.set_status(axum::http::StatusCode::NOT_FOUND);
    }

    view! { <h1 style="margin:0;text-align:center">"Not Found"</h1> }
}

/// Renders the home page of your application.
#[component]
fn StartPage(action: ServerAction<Login>) -> impl IntoView {
    let response = move || action.value().get();
    let site_name = use_context::<PortalConfig>().unwrap_or_default().site_name;

    view! {
        <ActionForm action>
            <Card class="w-full sm:w-sm">
                <CardHeader>
                    <CardTitle>{format!("Welcome to {site_name}!")}</CardTitle>
                </CardHeader>
                <CardContent>
                    <div class="form grid gap-6">
                        <Show when=move || { matches!(response(), Some(Err(_))) }>
                            <Alert variant="destructive">
                                {icon!(icondata::FiAlertCircle)}
                                <AlertTitle>"Something went wrong!"</AlertTitle>
                                <AlertDescription>
                                    {if let Some(Err(err)) = response() {
                                        match err {
                                            ServerFnError::ServerError(msg) => msg,
                                            _ => err.to_string(),
                                        }
                                    } else {
                                        String::new()
                                    }}
                                </AlertDescription>
                            </Alert>
                        </Show>
                        <div class="grid gap-2">
                            <Label label_for="card-form-username">"Username"</Label>
                            <Input
                                input_type="text"
                                name="username"
                                attr:required="true"
                                id="card-form-username"
                            />
                        </div>
                        <div class="grid gap-2">
                            <Label label_for="card-form-password">"Password"</Label>
                            <Input
                                input_type="password"
                                attr:required="true"
                                name="password"
                                attr:minlength="3"
                                attr:maxlength="20"
                                id="card-form-password"
                            />
                        </div>
                    </div>
                </CardContent>
                <CardFooter class="flex flex-col items-center gap-2">
                    <Button button_type="submit" class="w-full">
                        "Log in"
                    </Button>
                    <p class="mt-4 text-center text-sm">
                        "Don't have an account? "
                        <a href="/register" class="underline-offset-4 hover:underline">
                            "Sign up"
                        </a>
                    </p>
                </CardFooter>
            </Card>
        </ActionForm>
    }
}

#[component]
fn RegisterPage(action: ServerAction<Register>) -> impl IntoView {
    // Resolve the registration switch server-side so a closed portal renders the notice instead of
    // the form. The `register` server fn enforces it regardless; this only gates the UI.
    let open = Resource::new(|| (), |()| registration_open_status());

    view! {
        <Suspense fallback=|| ()>
            {move || Suspend::new(async move {
                if open.await.unwrap_or(false) {
                    view! { <RegisterForm action /> }.into_any()
                } else {
                    view! { <RegistrationClosed /> }.into_any()
                }
            })}
        </Suspense>
    }
}

#[component]
fn RegistrationClosed() -> impl IntoView {
    view! {
        <Card class="w-full sm:w-sm">
            <CardHeader>
                <CardTitle>"Registration closed"</CardTitle>
            </CardHeader>
            <CardContent>
                <Alert>
                    {icon!(icondata::FiAlertCircle)}
                    <AlertTitle>"Signups are disabled"</AlertTitle>
                    <AlertDescription>
                        "New account registration is currently closed. Please check back later."
                    </AlertDescription>
                </Alert>
            </CardContent>
            <CardFooter class="flex flex-col items-center gap-2">
                <a href="/" class="underline-offset-4 hover:underline">
                    "Back"
                </a>
            </CardFooter>
        </Card>
    }
}

#[component]
fn RegisterForm(action: ServerAction<Register>) -> impl IntoView {
    let response = move || action.value().get();
    let site_name = use_context::<PortalConfig>().unwrap_or_default().site_name;

    view! {
        <ActionForm action>
            <Card class="w-full sm:w-sm">
                <CardHeader>
                    <CardTitle>{format!("Signup to {site_name}!")}</CardTitle>
                </CardHeader>
                <CardContent>
                    <div class="form grid gap-6">
                        <Show when=move || { matches!(response(), Some(Err(_))) }>
                            <Alert variant="destructive">
                                {icon!(icondata::FiAlertCircle)}
                                <AlertTitle>"Something went wrong!"</AlertTitle>
                                <AlertDescription>
                                    {if let Some(Err(err)) = response() {
                                        match err {
                                            ServerFnError::ServerError(msg) => msg,
                                            _ => err.to_string(),
                                        }
                                    } else {
                                        String::new()
                                    }}
                                </AlertDescription>
                            </Alert>
                        </Show>
                        <div class="grid gap-2">
                            <Label label_for="card-form-username">"Username"</Label>
                            <Input
                                input_type="text"
                                name="username"
                                attr:required="true"
                                attr:minlength="3"
                                attr:maxlength="20"
                                id="card-form-username"
                            />
                        </div>
                        <div class="grid gap-2">
                            <Label label_for="card-form-password">"Password"</Label>
                            <Input
                                input_type="password"
                                attr:required="true"
                                name="password"
                                attr:minlength="3"
                                attr:maxlength="20"
                                id="card-form-password"
                            />
                        </div>
                        <div class="grid gap-2">
                            <Label label_for="card-form-password">"Confirm"</Label>
                            <Input
                                input_type="password"
                                attr:required="true"
                                attr:minlength="3"
                                attr:maxlength="20"
                                name="confirm"
                                id="card-form-confirm"
                            />
                        </div>
                    </div>
                </CardContent>
                <CardFooter class="flex flex-col items-center gap-2">
                    <Button button_type="submit" class="w-full">
                        "Sign up"
                    </Button>
                    <p class="mt-4 text-center text-sm">
                        <a href="/" class="underline-offset-4 hover:underline">
                            "Cancel"
                        </a>
                    </p>
                </CardFooter>
            </Card>
        </ActionForm>
    }
}

#[island]
fn ServerList() -> impl IntoView {
    let resource = LocalResource::new(server_list);

    view! {
        <Card class="w-full sm:w-sm">
            <CardHeader>
                <CardTitle>"Server Status"</CardTitle>
            </CardHeader>
            <CardContent>
                <Transition
                fallback=move || view! {
                    <div class="flex items-center space-x-10 m-3">
                        <div class="space-y-8">
                            <Skeleton class="h-5 w-[250px] rounded-md" />
                            <Skeleton class="h-5 w-[250px] rounded-md" />
                        </div>
                    </div>
                }
                >
                    {move || {
                        resource
                            .get()
                            .map(|result| {
                                view! {
                                    {result
                                        .unwrap_or_default()
                                        .into_iter()
                                        .map(|(name, online)| {
                                            view! {
                                                <Item size="sm">
                                                    <ItemMedia>
                                                        {move || {
                                                            if online {
                                                                {
                                                                    icon!(
                                                                        icondata::AiCheckCircleFilled, class="size-5", style="fill:green"
                                                                    )
                                                                }
                                                            } else {
                                                                {
                                                                    icon!(
                                                                        icondata::ChCircleCross, class="size-5", style="stroke:red"
                                                                    )
                                                                }
                                                            }
                                                        }}
                                                    </ItemMedia>
                                                    <ItemContent class="block">
                                                        <ItemTitle>{name}</ItemTitle>
                                                    </ItemContent>
                                                </Item>
                                            }
                                        })
                                        .collect_view()}
                                }
                                    .into_view()
                            })
                    }}
                </Transition>
            </CardContent>
        </Card>
    }
}

/// The icon for a download's platform. `any` is platform-neutral (an addon pack), not unknown, so
/// it gets the globe rather than a question mark; an unrecognised value lands there too.
fn platform_icon(platform: &str) -> AnyView {
    match platform {
        "windows" => icon!(icondata::BsWindows, class = "size-4").into_any(),
        "macos" => icon!(icondata::BsApple, class = "size-4").into_any(),
        "linux" => icon!(icondata::SiLinux, class = "size-4").into_any(),
        _ => icon!(icondata::BsGlobe, class = "size-4").into_any(),
    }
}

/// One download as a full-width link row: platform icon, label, the operator's note as a badge, and
/// a download affordance on the right.
fn download_row(download: Download) -> impl IntoView {
    let Download {
        label,
        url,
        platform,
        note,
        ..
    } = download;
    view! {
        // `rel` because these are operator-set links to other origins: without `noopener` the target
        // page gets a handle on this one through `window.opener`.
        <a href=url target="_blank" rel="noopener noreferrer">
            <Item size="sm">
                <ItemMedia>{platform_icon(&platform)}</ItemMedia>
                <ItemContent class="block">
                    <ItemTitle>
                        {label}
                        {(!note.is_empty())
                            .then(|| {
                                view! { <Badge variant="secondary" class="ml-2">{note}</Badge> }
                            })}
                    </ItemTitle>
                </ItemContent>
                <ItemActions>{icon!(icondata::FiDownload, class = "size-4")}</ItemActions>
            </Item>
        </a>
    }
}

/// One scope's downloads.
///
/// A realm scope always names itself: an operator with a live realm and a PTR may have configured a
/// client for only one of them, and an unlabelled list would read as applying to both. The site-wide
/// scope names itself only when it shares the card, since alone it *is* the whole card.
fn download_group(group: DownloadGroup, sole_group: bool) -> impl IntoView {
    let heading = match group.realm {
        Some(realm) => Some(realm),
        None if sole_group => None,
        None => Some("All realms".to_owned()),
    };
    let sections = kind_sections(group.items);
    // Sections earn their headings the same way: one kind is just a list.
    let name_sections = sections.len() > 1;
    view! {
        {heading.map(|text| view! { <SectionHeading text /> })}
        <ItemGroup>
            {sections
                .into_iter()
                .map(|(kind, items)| {
                    view! {
                        {name_sections.then(|| view! { <SectionHeading text=kind.to_owned() /> })}
                        {items.into_iter().map(download_row).collect_view()}
                    }
                })
                .collect_view()}
        </ItemGroup>
    }
}

/// A small muted label above a run of download rows (a realm name, or a kind).
#[component]
fn SectionHeading(text: String) -> impl IntoView {
    view! {
        <p class="mt-2 text-xs uppercase tracking-wide text-[var(--muted-foreground)]">{text}</p>
    }
}

/// The operator-configured download links, grouped by realm with the site-wide set first.
///
/// A plain component rather than an `#[island]`: the rows are static operator config, so the
/// resource resolves during SSR and the card costs nothing in the WASM bundle. (`ServerList` is an
/// island only because its cache is provided to the server-fn handler alone.)
#[component]
fn DownloadsCard() -> impl IntoView {
    let downloads = Resource::new(|| (), |()| list_downloads());
    view! {
        <Suspense fallback=|| ()>
            {move || Suspend::new(async move {
                let groups = downloads.await.unwrap_or_default();
                // An operator who has configured nothing gets no empty card.
                (!groups.is_empty())
                    .then(|| {
                        let sole_group = groups.len() == 1;
                        view! {
                            <Card class="w-full sm:w-sm">
                                <CardHeader>
                                    <CardTitle>"Downloads"</CardTitle>
                                </CardHeader>
                                <CardContent>
                                    {groups
                                        .into_iter()
                                        .map(|group| download_group(group, sole_group))
                                        .collect_view()}
                                </CardContent>
                            </Card>
                        }
                    })
            })}
        </Suspense>
    }
}

#[component]
fn HomePage(action: ServerAction<Logout>) -> impl IntoView {
    // The Hire-a-Bot feature is operator-gated (PORTAL_HIRE_A_BOT); hide its entry point when off.
    let hire_enabled = use_context::<PortalConfig>()
        .unwrap_or_default()
        .hire_enabled;
    // Staff-only entry points (bug-report triage) are gated on gmlevel, resolved from this resource.
    let user = Resource::new(|| (), |()| get_user());
    view! {
        <div class="flex w-full max-w-md flex-col gap-6">
            <ServerList />
            <DownloadsCard />
            <Card class="w-full sm:w-sm">
                <CardHeader>
                    <CardTitle>"Menu"</CardTitle>
                </CardHeader>
                <CardContent>
                    <ItemGroup>
                        {hire_enabled
                            .then(|| {
                                view! {
                                    <a href="/hire">
                                        <Item size="sm">
                                            <ItemMedia>
                                                {icon!(icondata::FiUserPlus, class = "size-4")}
                                            </ItemMedia>
                                            <ItemContent class="block">
                                                <ItemTitle>"Hire a Bot"</ItemTitle>
                                            </ItemContent>
                                        </Item>
                                    </a>
                                }
                            })}
                        <a href="/tickets">
                            <Item size="sm">
                                <ItemMedia>{icon!(icondata::FiInbox, class="size-4")}</ItemMedia>
                                <ItemContent class="block">
                                    <ItemTitle>"Tickets"</ItemTitle>
                                </ItemContent>
                            </Item>
                        </a>
                        // Bug-report triage is staff-only; render the entry point only for GMs.
                        <Suspense>
                            {move || Suspend::new(async move {
                                let is_gm = user
                                    .await
                                    .ok()
                                    .flatten()
                                    .is_some_and(|u| u.gmlevel >= GM_LEVEL);
                                is_gm
                                    .then(|| {
                                        view! {
                                            <a href="/admin/bugreports">
                                                <Item size="sm">
                                                    <ItemMedia>
                                                        {icon!(icondata::FiAlertTriangle, class = "size-4")}
                                                    </ItemMedia>
                                                    <ItemContent class="block">
                                                        <ItemTitle>"Bug reports"</ItemTitle>
                                                    </ItemContent>
                                                </Item>
                                            </a>
                                        }
                                    })
                            })}
                        </Suspense>
                        <a href="/settings">
                            <Item size="sm">
                                <ItemMedia>{icon!(icondata::FiSettings, class="size-4")}</ItemMedia>
                                <ItemContent class="block">
                                    <ItemTitle>"Settings"</ItemTitle>
                                </ItemContent>
                            </Item>
                        </a>
                        // Logout goes through an `ActionForm` (a native form POST) rather than an
                        // `on:click` handler: the portal runs in islands mode and `HomePage` is not
                        // an island, so a JS click handler here is never hydrated. The `logout`
                        // server fn clears the session and redirects to "/". The button is styled to
                        // match the anchor rows (hover + pointer cursor) in `style/main.scss`.
                        <ActionForm action>
                            <button type="submit">
                                <Item size="sm">
                                    <ItemMedia>
                                        {icon!(icondata::FiLogOut, class = "size-4")}
                                    </ItemMedia>
                                    <ItemContent class="block">
                                        <ItemTitle>"Logout"</ItemTitle>
                                    </ItemContent>
                                </Item>
                            </button>
                        </ActionForm>
                    </ItemGroup>
                </CardContent>
            </Card>
        </div>
    }
}

#[component]
fn SettingsPage(action: ServerAction<Settings>) -> impl IntoView {
    let response = move || action.value().get();
    view! {
        <ActionForm action>
            <Card class="w-full sm:w-sm">
                <CardHeader>
                    <CardTitle>"Settings"</CardTitle>
                </CardHeader>
                <CardContent>
                    <div class="form grid gap-6">
                        <Show when=move || { matches!(response(), Some(Err(_))) }>
                            <Alert variant="destructive">
                                {icon!(icondata::FiAlertCircle)}
                                <AlertTitle>"Something went wrong!"</AlertTitle>
                                <AlertDescription>
                                    {if let Some(Err(err)) = response() {
                                        match err {
                                            ServerFnError::ServerError(msg) => msg,
                                            _ => err.to_string(),
                                        }
                                    } else {
                                        String::new()
                                    }}
                                </AlertDescription>
                            </Alert>
                        </Show>
                        <div class="grid gap-2">
                            <Label label_for="card-form-username">"Old Password"</Label>
                            <Input
                                input_type="password"
                                name="old_password"
                                attr:required="true"
                                id="card-form-old-password"
                            />
                        </div>
                        <div class="grid gap-2">
                            <Label label_for="card-form-password">"Password"</Label>
                            <Input
                                input_type="password"
                                attr:required="true"
                                name="password"
                                id="card-form-password"
                            />
                        </div>
                        <div class="grid gap-2">
                            <Label label_for="card-form-password">"Confirm"</Label>
                            <Input
                                input_type="password"
                                attr:required="true"
                                name="confirm"
                                id="card-form-confirm"
                            />
                        </div>
                    </div>
                </CardContent>
                <CardFooter class="flex flex-col items-center gap-2">
                    <Button button_type="submit" class="w-full">
                        "Save"
                    </Button>
                    <p class="mt-4 text-center text-sm">
                        <a href="/home" class="underline-offset-4 hover:underline">
                            "Cancel"
                        </a>
                    </p>
                </CardFooter>
            </Card>
        </ActionForm>
    }
}

#[component]
fn HirePage(action: ServerAction<HireBot>) -> impl IntoView {
    let response = move || action.value().get();
    // The player's own characters fill the "who knows this bot" dropdown — the requester whose
    // accumulated trade discount is checked.
    let characters = Resource::new(|| (), |()| list_my_characters());
    view! {
        <ActionForm action>
            <Card class="w-full sm:w-sm">
                <CardHeader>
                    <CardTitle>"Hire a Bot"</CardTitle>
                </CardHeader>
                <CardContent>
                    <div class="form grid gap-6">
                        <Show when=move || { matches!(response(), Some(Err(_))) }>
                            <Alert variant="destructive">
                                {icon!(icondata::FiAlertCircle)}
                                <AlertTitle>"Cannot hire"</AlertTitle>
                                <AlertDescription>
                                    {if let Some(Err(err)) = response() {
                                        match err {
                                            ServerFnError::ServerError(msg) => msg,
                                            _ => err.to_string(),
                                        }
                                    } else {
                                        String::new()
                                    }}
                                </AlertDescription>
                            </Alert>
                        </Show>
                        <Show when=move || { matches!(response(), Some(Ok(_))) }>
                            <Alert>
                                {icon!(icondata::AiCheckCircleFilled)}
                                <AlertTitle>"Hired"</AlertTitle>
                                <AlertDescription>
                                    {if let Some(Ok(msg)) = response() { msg } else { String::new() }}
                                </AlertDescription>
                            </Alert>
                        </Show>
                        <p class="text-sm">
                            "Hire a bot you have built up a trade discount with (by trading it gold "
                            "in-world). Pick the character that knows it, then the bot's name."
                        </p>
                        <div class="grid gap-2">
                            <Label label_for="hire-form-requester">"Your character"</Label>
                            <select
                                name="requester"
                                id="hire-form-requester"
                                required="true"
                                class="border rounded-md p-2 bg-transparent"
                            >
                                <Suspense fallback=|| {
                                    view! { <option disabled=true>"Loading…"</option> }
                                }>
                                    {move || Suspend::new(async move {
                                        characters
                                            .await
                                            .unwrap_or_default()
                                            .into_iter()
                                            .map(|CharSummary { name, level }| {
                                                view! {
                                                    <option value=name.clone()>
                                                        {format!("{name} (level {level})")}
                                                    </option>
                                                }
                                            })
                                            .collect_view()
                                    })}
                                </Suspense>
                            </select>
                        </div>
                        <div class="grid gap-2">
                            <Label label_for="hire-form-bot">"Bot name"</Label>
                            <Input
                                input_type="text"
                                name="bot"
                                attr:required="true"
                                id="hire-form-bot"
                            />
                        </div>
                    </div>
                </CardContent>
                <CardFooter class="flex flex-col items-center gap-2">
                    <Button button_type="submit" class="w-full">
                        "Hire"
                    </Button>
                    <p class="mt-4 text-center text-sm">
                        <a href="/home" class="underline-offset-4 hover:underline">
                            "Back"
                        </a>
                    </p>
                </CardFooter>
            </Card>
        </ActionForm>
    }
}

/// A small coloured pill for a ticket status.
fn status_badge(status: &str) -> AnyView {
    let classes = match status {
        "open" => "bg-blue-100 text-blue-800",
        "assigned" => "bg-amber-100 text-amber-800",
        "escalated" => "bg-red-100 text-red-800",
        "resolved" => "bg-green-100 text-green-800",
        "closed" => "bg-gray-200 text-gray-700",
        _ => "bg-gray-100 text-gray-700",
    };
    let label = status_label(status);
    view! {
        <span class=format!("inline-block rounded px-2 py-0.5 text-xs font-medium {classes}")>
            {label}
        </span>
    }
    .into_any()
}

/// The tickets list: "My tickets" for a normal user (scoped to their own characters), or "Tickets"
/// for a GM (all tickets). A normal user with none sees "You have no tickets" instead of the table.
#[component]
fn TicketsPage() -> impl IntoView {
    let user = Resource::new(|| (), |()| get_user());
    let tickets = Resource::new(|| (), |()| list_tickets());
    view! {
        <Card class="w-full sm:w-lg">
            <CardHeader>
                <CardTitle>
                    <Suspense fallback=|| view! { "Tickets" }>
                        {move || Suspend::new(async move {
                            let is_gm = user
                                .await
                                .ok()
                                .flatten()
                                .is_some_and(|u| u.gmlevel >= GM_LEVEL);
                            if is_gm { "Tickets" } else { "My tickets" }
                        })}
                    </Suspense>
                </CardTitle>
            </CardHeader>
            <CardContent>
                <Transition fallback=move || view! { <p class="text-sm">"Loading…"</p> }>
                    {move || Suspend::new(async move {
                        let is_gm = user
                            .await
                            .ok()
                            .flatten()
                            .is_some_and(|u| u.gmlevel >= GM_LEVEL);
                        let rows = tickets.await.unwrap_or_default();
                        if rows.is_empty() {
                            return if is_gm {
                                view! { <p class="text-sm">"There are no tickets."</p> }.into_any()
                            } else {
                                view! { <p class="text-sm">"You have no tickets."</p> }.into_any()
                            };
                        }
                        view! {
                            <table class="w-full text-sm border-collapse">
                                <thead>
                                    <tr class="border-b text-left">
                                        <th class="p-2 font-medium">"Character"</th>
                                        <th class="p-2 font-medium">"Category"</th>
                                        <th class="p-2 font-medium">"Status"</th>
                                        <th class="p-2 font-medium">"Updated"</th>
                                    </tr>
                                </thead>
                                <tbody>
                                    {rows
                                        .into_iter()
                                        .map(|t| {
                                            let href = format!("/tickets/{}", t.id);
                                            view! {
                                                <tr class="border-b hover:bg-[var(--muted)]">
                                                    <td class="p-2">
                                                        <a
                                                            href=href
                                                            class="underline-offset-4 hover:underline"
                                                            title=t.preview
                                                        >
                                                            {t.character_name}
                                                        </a>
                                                    </td>
                                                    <td class="p-2">{t.category}</td>
                                                    <td class="p-2">{status_badge(&t.status)}</td>
                                                    <td class="p-2 whitespace-nowrap">
                                                        {format_timestamp(t.updated_at)}
                                                    </td>
                                                </tr>
                                            }
                                        })
                                        .collect_view()}
                                </tbody>
                            </table>
                        }
                            .into_any()
                    })}
                </Transition>
            </CardContent>
            <CardFooter class="flex flex-col items-center gap-2">
                <a href="/home" class="underline-offset-4 hover:underline text-sm">
                    "Back"
                </a>
            </CardFooter>
        </Card>
    }
}

/// A single ticket: details, the comment thread, a comment form for everyone, and GM-only status
/// controls. Loads via the `:id` route param and refetches whenever a comment or status change is
/// submitted.
#[component]
fn TicketDetailPage() -> impl IntoView {
    let params = use_params_map();
    let ticket_id = move || {
        params
            .read()
            .get("id")
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(0)
    };

    let comment = ServerAction::<AddTicketComment>::new();
    let status = ServerAction::<SetTicketStatus>::new();

    let ticket = Resource::new(
        move || (ticket_id(), comment.version().get(), status.version().get()),
        move |(id, _, _)| get_ticket(id),
    );

    view! {
        <div class="flex w-full max-w-lg flex-col gap-6">
            <Transition fallback=move || view! { <p class="text-sm">"Loading…"</p> }>
                {move || Suspend::new(async move {
                    match ticket.await {
                        Ok(detail) => {
                            view! { <TicketView detail comment status /> }.into_any()
                        }
                        Err(err) => {
                            let msg = match err {
                                ServerFnError::ServerError(m) => m,
                                other => other.to_string(),
                            };
                            view! {
                                <Card class="w-full sm:w-lg">
                                    <CardHeader>
                                        <CardTitle>"Ticket"</CardTitle>
                                    </CardHeader>
                                    <CardContent>
                                        <Alert variant="destructive">
                                            {icon!(icondata::FiAlertCircle)}
                                            <AlertTitle>"Cannot open ticket"</AlertTitle>
                                            <AlertDescription>{msg}</AlertDescription>
                                        </Alert>
                                    </CardContent>
                                    <CardFooter class="flex flex-col items-center gap-2">
                                        <a
                                            href="/tickets"
                                            class="underline-offset-4 hover:underline text-sm"
                                        >
                                            "Back"
                                        </a>
                                    </CardFooter>
                                </Card>
                            }
                                .into_any()
                        }
                    }
                })}
            </Transition>
        </div>
    }
}

/// Renders a single fetched [`TicketDetail`]: header, body, comment thread, the comment form, and —
/// for a GM (`detail.can_manage`) — the status-management form.
#[component]
fn TicketView(
    detail: TicketDetail,
    comment: ServerAction<AddTicketComment>,
    status: ServerAction<SetTicketStatus>,
) -> impl IntoView {
    let TicketDetail {
        id,
        character_name,
        category,
        status: ticket_status,
        text,
        conclusion,
        assignee_name,
        created_at,
        comments,
        can_manage,
    } = detail;

    let comment_error = move || match comment.value().get() {
        Some(Err(ServerFnError::ServerError(msg))) => Some(msg),
        Some(Err(other)) => Some(other.to_string()),
        _ => None,
    };
    let status_error = move || match status.value().get() {
        Some(Err(ServerFnError::ServerError(msg))) => Some(msg),
        Some(Err(other)) => Some(other.to_string()),
        _ => None,
    };

    let conclusion_block = (!conclusion.is_empty()).then(|| {
        view! {
            <div class="rounded-md border border-green-200 bg-green-50 p-3">
                <p class="text-xs font-medium text-green-800">"Resolution"</p>
                <p class="mt-1 whitespace-pre-wrap text-sm">{conclusion.clone()}</p>
            </div>
        }
    });
    let assignee_block = assignee_name
        .clone()
        .map(|name| view! { <p class="text-xs text-gray-500">"Handled by " {name}</p> });

    let manage_block = can_manage.then(|| {
        let current = ticket_status.clone();
        view! {
            <Card class="w-full sm:w-lg">
                <CardHeader>
                    <CardTitle>"Manage ticket"</CardTitle>
                </CardHeader>
                <CardContent>
                    <ActionForm action=status>
                        <input type="hidden" name="ticket_id" value=id />
                        <div class="form grid gap-4">
                            <Show when=move || status_error().is_some()>
                                <Alert variant="destructive">
                                    {icon!(icondata::FiAlertCircle)}
                                    <AlertTitle>"Could not update"</AlertTitle>
                                    <AlertDescription>
                                        {move || status_error().unwrap_or_default()}
                                    </AlertDescription>
                                </Alert>
                            </Show>
                            <div class="grid gap-2">
                                <Label label_for="ticket-status">"Status"</Label>
                                <select
                                    name="status"
                                    id="ticket-status"
                                    class="border rounded-md p-2 bg-transparent"
                                >
                                    {TICKET_STATUSES
                                        .iter()
                                        .map(|s| {
                                            let s: &str = s;
                                            let selected = current == s;
                                            view! {
                                                <option value=s selected=selected>
                                                    {status_label(s)}
                                                </option>
                                            }
                                        })
                                        .collect_view()}
                                </select>
                            </div>
                            <div class="grid gap-2">
                                <Label label_for="ticket-conclusion">"Resolution note"</Label>
                                <textarea
                                    name="conclusion"
                                    id="ticket-conclusion"
                                    rows="2"
                                    class="border rounded-md p-2 bg-transparent"
                                >
                                    {conclusion}
                                </textarea>
                            </div>
                            <Button button_type="submit" class="w-full">
                                "Save status"
                            </Button>
                        </div>
                    </ActionForm>
                </CardContent>
            </Card>
        }
    });

    view! {
        <Card class="w-full sm:w-lg">
            <CardHeader>
                <CardTitle>
                    {format!("Ticket #{id}")} " · " {category}
                </CardTitle>
            </CardHeader>
            <CardContent>
                <div class="grid gap-4">
                    <div class="flex flex-wrap items-center gap-2 text-sm">
                        <span class="font-medium">{character_name}</span>
                        {status_badge(&ticket_status)}
                        <span class="text-xs text-gray-500">
                            "Opened " {format_timestamp(created_at)}
                        </span>
                    </div>
                    {assignee_block}
                    <p class="whitespace-pre-wrap text-sm">{text}</p>
                    {conclusion_block}
                </div>
            </CardContent>
            <CardFooter class="flex flex-col items-center gap-2">
                <a href="/tickets" class="underline-offset-4 hover:underline text-sm">
                    "Back to tickets"
                </a>
            </CardFooter>
        </Card>

        <Card class="w-full sm:w-lg">
            <CardHeader>
                <CardTitle>"Comments"</CardTitle>
            </CardHeader>
            <CardContent>
                <div class="grid gap-3">
                    {if comments.is_empty() {
                        view! { <p class="text-sm text-gray-500">"No comments yet."</p> }
                            .into_any()
                    } else {
                        comments
                            .into_iter()
                            .map(|c| {
                                view! {
                                    <div class="rounded-md border p-3">
                                        <div class="flex items-center gap-2 text-xs text-gray-500">
                                            <span class="font-medium text-gray-700">
                                                {c.author_name}
                                            </span>
                                            {c
                                                .is_gm
                                                .then(|| {
                                                    view! {
                                                        <span class="rounded bg-amber-100 px-1.5 py-0.5 text-amber-800">
                                                            "GM"
                                                        </span>
                                                    }
                                                })}
                                            <span>{format_timestamp(c.created_at)}</span>
                                        </div>
                                        <p class="mt-1 whitespace-pre-wrap text-sm">{c.body}</p>
                                    </div>
                                }
                            })
                            .collect_view()
                            .into_any()
                    }}
                    <ActionForm action=comment>
                        <input type="hidden" name="ticket_id" value=id />
                        <div class="form grid gap-2">
                            <Show when=move || comment_error().is_some()>
                                <Alert variant="destructive">
                                    {icon!(icondata::FiAlertCircle)}
                                    <AlertTitle>"Could not post"</AlertTitle>
                                    <AlertDescription>
                                        {move || comment_error().unwrap_or_default()}
                                    </AlertDescription>
                                </Alert>
                            </Show>
                            <Label label_for="ticket-comment">"Add a comment"</Label>
                            <textarea
                                name="body"
                                id="ticket-comment"
                                rows="3"
                                required="true"
                                class="border rounded-md p-2 bg-transparent"
                            ></textarea>
                            <Button button_type="submit" class="w-full">
                                "Post comment"
                            </Button>
                        </div>
                    </ActionForm>
                </div>
            </CardContent>
        </Card>

        {manage_block}
    }
}

/// A small coloured status pill for a bug report's triage state.
fn bug_status_badge(status: &str) -> AnyView {
    let classes = match status {
        "new" => "bg-blue-100 text-blue-800",
        "in_progress" => "bg-amber-100 text-amber-800",
        "ready_for_test" => "bg-teal-100 text-teal-800",
        "resolved" => "bg-green-100 text-green-800",
        "wont_fix" => "bg-gray-200 text-gray-700",
        "duplicate" => "bg-purple-100 text-purple-800",
        _ => "bg-gray-100 text-gray-700",
    };
    let label = crate::bug_report::status_label(status);
    view! {
        <span class=format!("inline-block rounded px-2 py-0.5 text-xs font-medium {classes}")>
            {label}
        </span>
    }
    .into_any()
}

/// Percent-encodes a string as a single URL query-string value: everything outside the RFC 3986
/// unreserved set is escaped (so `&`, `=`, spaces, and `%` survive), which lets us nest one query
/// string inside another via the `from` breadcrumb the detail page reads for its Back link.
fn encode_query_value(s: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(b));
            }
            // Infallible: writing to a String never errors.
            _ => {
                let _ = write!(out, "%{b:02X}");
            }
        }
    }
    out
}

/// Builds the bug-report list's query string (`tab=…&status=…&q=…&page=…`) from the active view
/// state, omitting the defaults (empty status, empty search, page 1) for tidy URLs. `q` is percent-
/// encoded; `tab`/`status` are fixed vocabulary. Shared by the tab, chip, and pager links and by the
/// `from` breadcrumb so Back can restore the exact list view.
fn bug_list_query(tab: &str, status: &str, q: &str, page: i64) -> String {
    use std::fmt::Write as _;
    let mut out = format!("tab={tab}");
    if !status.is_empty() {
        let _ = write!(out, "&status={status}");
    }
    if !q.is_empty() {
        let _ = write!(out, "&q={}", encode_query_value(q));
    }
    if page > 1 {
        let _ = write!(out, "&page={page}");
    }
    out
}

/// Staff-only triage list of in-game bug reports, newest first. Split into Open / Closed tabs, with
/// per-status chips scoped to the active tab, a freetext search box, and pagination — all driven by
/// URL query params via plain links / a GET form (full navigation), so it needs no client hydration.
#[component]
fn BugReportsPage() -> impl IntoView {
    let query = use_query_map();
    let tab = move || {
        if query.read().get("tab").as_deref() == Some("closed") {
            "closed".to_owned()
        } else {
            "open".to_owned()
        }
    };
    let status = move || query.read().get("status").unwrap_or_default();
    // The GET search form encodes spaces as `+` (application/x-www-form-urlencoded), but
    // leptos_router only percent-decodes query values, so `+` arrives literally. Fold it back to a
    // space here; our own links (chips/pager/back) encode spaces as `%20`, so they're unaffected.
    let search = move || query.read().get("q").unwrap_or_default().replace('+', " ");
    let page = move || {
        query
            .read()
            .get("page")
            .and_then(|s| s.parse::<i32>().ok())
            .filter(|p| *p >= 1)
            .unwrap_or(1)
    };

    let reports = Resource::new(
        move || (tab(), status(), search(), page()),
        |(tab, status, q, page)| list_bug_reports(tab, status, q, page),
    );

    view! {
        <Card class="w-full sm:w-4xl">
            <CardHeader>
                <CardTitle>"Bug reports"</CardTitle>
            </CardHeader>
            <CardContent>
                // Open / Closed tabs — switching keeps the search but resets status and page.
                <div class="mb-3 flex gap-1 border-b text-sm">
                    {move || {
                        let cur = tab();
                        let q = search();
                        ["open", "closed"]
                            .into_iter()
                            .map(|value| {
                                let active = cur == value;
                                let href = format!(
                                    "/admin/bugreports?{}",
                                    bug_list_query(value, "", &q, 1),
                                );
                                let label = if value == "open" { "Open" } else { "Closed" };
                                let cls = if active {
                                    "border-amber-500 text-amber-900 font-medium"
                                } else {
                                    "border-transparent text-gray-500 hover:text-gray-800"
                                };
                                view! {
                                    <a href=href class=format!("border-b-2 px-3 py-1.5 {cls}")>
                                        {label}
                                    </a>
                                }
                            })
                            .collect_view()
                    }}
                </div>
                <div class="mb-4 flex flex-wrap items-center justify-between gap-2">
                    // Freetext search (GET form → full navigation, resets to page 1 within the tab).
                    <form
                        method="get"
                        action="/admin/bugreports"
                        class="flex items-center gap-2"
                    >
                        <input type="hidden" name="tab" value=tab />
                        <input
                            type="text"
                            name="q"
                            value=search
                            placeholder="Search account, character, description…"
                            class="border rounded-md px-2 py-1 text-sm bg-transparent"
                        />
                        <Button button_type="submit" class="text-xs">
                            "Search"
                        </Button>
                        {move || {
                            (!search().is_empty())
                                .then(|| {
                                    let href = format!("/admin/bugreports?tab={}", tab());
                                    view! {
                                        <a
                                            href=href
                                            class="text-xs underline-offset-4 hover:underline"
                                        >
                                            "Clear"
                                        </a>
                                    }
                                })
                        }}
                    </form>
                    <a
                        href="/admin/bugreports/export"
                        download="omangos-unfixed-bugs.json"
                        class="rounded bg-amber-600 px-3 py-1 text-xs font-medium text-white hover:bg-amber-700"
                        title="Download all unfixed (new / in progress) reports as a JSON file"
                    >
                        "Export unfixed"
                    </a>
                </div>
                // Per-status chips, scoped to the active tab.
                <div class="mb-4 flex flex-wrap gap-2 text-xs">
                    {move || {
                        let cur_tab = tab();
                        let cur_status = status();
                        let q = search();
                        let tab_statuses: &[&str] = if cur_tab == "closed" {
                            &CLOSED_STATUSES
                        } else {
                            &OPEN_STATUSES
                        };
                        let chip_class = |active: bool| {
                            format!(
                                "rounded px-2 py-0.5 {}",
                                if active {
                                    "bg-amber-200 text-amber-900"
                                } else {
                                    "bg-gray-100 text-gray-700"
                                },
                            )
                        };
                        let mut chips = vec![
                            view! {
                                <a
                                    href=format!(
                                        "/admin/bugreports?{}",
                                        bug_list_query(&cur_tab, "", &q, 1),
                                    )
                                    class=chip_class(cur_status.is_empty())
                                >
                                    "All"
                                </a>
                            }
                                .into_any(),
                        ];
                        chips
                            .extend(
                                tab_statuses
                                    .iter()
                                    .map(|s| {
                                        let s: &str = s;
                                        let href = format!(
                                            "/admin/bugreports?{}",
                                            bug_list_query(&cur_tab, s, &q, 1),
                                        );
                                        view! {
                                            <a href=href class=chip_class(cur_status == s)>
                                                {crate::bug_report::status_label(s)}
                                            </a>
                                        }
                                            .into_any()
                                    }),
                            );
                        chips
                    }}
                </div>
                <Transition fallback=move || view! { <p class="text-sm">"Loading…"</p> }>
                    {move || Suspend::new(async move {
                        let data = reports
                            .await
                            .unwrap_or_else(|_| BugReportPage {
                                rows: Vec::new(),
                                total: 0,
                            });
                        let cur_tab = tab();
                        let cur_status = status();
                        let cur_search = search();
                        let cur_page = i64::from(page());
                        // Breadcrumb: the list's own query string, url-encoded, carried so the detail
                        // page's Back returns to this exact tab/filter/search/page.
                        let from = encode_query_value(
                            &bug_list_query(&cur_tab, &cur_status, &cur_search, cur_page),
                        );
                        if data.rows.is_empty() {
                            return view! { <p class="text-sm">"No bug reports."</p> }.into_any();
                        }
                        // `div_ceil` is still unstable for signed ints; total is non-negative here.
                        let pages = ((data.total + BUG_PAGE_SIZE - 1) / BUG_PAGE_SIZE).max(1);
                        let page_href = |p: i64| {
                            format!(
                                "/admin/bugreports?{}",
                                bug_list_query(&cur_tab, &cur_status, &cur_search, p),
                            )
                        };
                        let pager = (pages > 1)
                            .then(|| {
                                let prev = if cur_page > 1 {
                                    view! {
                                        <a
                                            href=page_href(cur_page - 1)
                                            class="underline-offset-4 hover:underline"
                                        >
                                            "‹ Prev"
                                        </a>
                                    }
                                        .into_any()
                                } else {
                                    view! { <span class="text-gray-400">"‹ Prev"</span> }.into_any()
                                };
                                let next = if cur_page < pages {
                                    view! {
                                        <a
                                            href=page_href(cur_page + 1)
                                            class="underline-offset-4 hover:underline"
                                        >
                                            "Next ›"
                                        </a>
                                    }
                                        .into_any()
                                } else {
                                    view! { <span class="text-gray-400">"Next ›"</span> }.into_any()
                                };
                                view! {
                                    <div class="mt-4 flex items-center justify-center gap-4 text-sm">
                                        {prev} <span>{format!("Page {cur_page} of {pages}")}</span>
                                        {next}
                                    </div>
                                }
                            });
                        // Anchor-rows (grid) rather than a <table> so the whole row links into triage —
                        // an <a> can't wrap a <tr>. `items-start` because a description shows in full and
                        // may wrap to several lines.
                        view! {
                            <div class="w-full text-sm">
                                <div class="grid grid-cols-[8rem_10rem_minmax(0,1fr)_auto_9rem] gap-2 border-b px-2 py-1.5 font-medium">
                                    <span>"Account"</span>
                                    <span>"Type"</span>
                                    <span>"Description"</span>
                                    <span>"Status"</span>
                                    <span>"Filed"</span>
                                </div>
                                {data
                                    .rows
                                    .into_iter()
                                    .map(|r| {
                                        let href = format!("/admin/bugreports/{}?from={from}", r.id);
                                        let kind = if r.suggestion {
                                            format!("{} 💡", r.report_type)
                                        } else {
                                            r.report_type
                                        };
                                        // Long category labels ("Loot / Vendor / Economy") are wider
                                        // than the column, so truncate and expose the full text on hover.
                                        let kind_title = kind.clone();
                                        view! {
                                            <a
                                                href=href
                                                class="grid grid-cols-[8rem_10rem_minmax(0,1fr)_auto_9rem] items-start gap-2 border-b px-2 py-2 hover:bg-[var(--muted)]"
                                            >
                                                <span class="min-w-0 truncate">{r.account_name}</span>
                                                <span class="min-w-0 truncate" title=kind_title>
                                                    {kind}
                                                </span>
                                                <span class="min-w-0 whitespace-pre-wrap break-words text-[var(--muted-foreground)]">
                                                    {r.content}
                                                </span>
                                                <span>{bug_status_badge(&r.status)}</span>
                                                <span class="whitespace-nowrap text-[var(--muted-foreground)]">
                                                    {format_timestamp(r.reported_at)}
                                                </span>
                                            </a>
                                        }
                                    })
                                    .collect_view()}
                            </div>
                            {pager}
                        }
                            .into_any()
                    })}
                </Transition>
            </CardContent>
            <CardFooter class="flex flex-col items-center gap-2">
                <a href="/home" class="underline-offset-4 hover:underline text-sm">
                    "Back"
                </a>
            </CardFooter>
        </Card>
    }
}

/// One bug report: description, the harvested context snapshot, and the staff triage form. Loads via
/// the `:id` route param and refetches when the triage form is submitted.
#[component]
fn BugReportDetailPage() -> impl IntoView {
    let params = use_params_map();
    let query = use_query_map();
    let report_id = move || {
        params
            .read()
            .get("id")
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(0)
    };
    // The list carries its (url-encoded) query string in `from` so Back returns to that exact view;
    // opened directly (no `from`), fall back to the unfiltered list.
    let back_href = move || match query.read().get("from") {
        Some(from) if !from.is_empty() => format!("/admin/bugreports?{from}"),
        _ => "/admin/bugreports".to_owned(),
    };

    let triage = ServerAction::<SetBugReportTriage>::new();
    // A maintainer viewing a report they filed themselves can expand its description here; refetch on
    // either that edit or a triage save so the page always reflects the latest state.
    let edit = ServerAction::<EditMyBugReport>::new();
    let report = Resource::new(
        move || (report_id(), triage.version().get(), edit.version().get()),
        move |(id, _, _)| get_bug_report(id),
    );

    view! {
        <div class="flex w-full max-w-2xl flex-col gap-6">
            <Transition fallback=move || view! { <p class="text-sm">"Loading…"</p> }>
                {move || Suspend::new(async move {
                    match report.await {
                        Ok(detail) => {
                            view! { <BugReportView detail triage edit back_href=back_href() /> }
                                .into_any()
                        }
                        Err(err) => {
                            let msg = match err {
                                ServerFnError::ServerError(m) => m,
                                other => other.to_string(),
                            };
                            view! {
                                <Card class="w-full sm:w-lg">
                                    <CardHeader>
                                        <CardTitle>"Bug report"</CardTitle>
                                    </CardHeader>
                                    <CardContent>
                                        <Alert variant="destructive">
                                            {icon!(icondata::FiAlertCircle)}
                                            <AlertTitle>"Cannot open report"</AlertTitle>
                                            <AlertDescription>{msg}</AlertDescription>
                                        </Alert>
                                    </CardContent>
                                    <CardFooter class="flex flex-col items-center gap-2">
                                        <a
                                            href=back_href()
                                            class="underline-offset-4 hover:underline text-sm"
                                        >
                                            "Back"
                                        </a>
                                    </CardFooter>
                                </Card>
                            }
                                .into_any()
                        }
                    }
                })}
            </Transition>
        </div>
    }
}

/// Renders a fetched [`BugReportDetail`]: header (with the reporting character's name, level, and
/// class), description, the harvested metadata JSON, and the staff triage form (status, category,
/// notes). `back_href` is the breadcrumb back to the list view the report was opened from.
#[component]
fn BugReportView(
    detail: BugReportDetail,
    triage: ServerAction<SetBugReportTriage>,
    edit: ServerAction<EditMyBugReport>,
    back_href: String,
) -> impl IntoView {
    let BugReportDetail {
        id,
        account_name,
        character_name,
        level,
        class,
        report_type,
        suggestion,
        content,
        status,
        dev_notes,
        metadata,
        reported_at,
        updated_at,
        can_edit_content,
    } = detail;

    let triage_error = move || match triage.value().get() {
        Some(Err(ServerFnError::ServerError(msg))) => Some(msg),
        Some(Err(other)) => Some(other.to_string()),
        _ => None,
    };
    let edit_error = move || match edit.value().get() {
        Some(Err(ServerFnError::ServerError(msg))) => Some(msg),
        Some(Err(other)) => Some(other.to_string()),
        _ => None,
    };

    // The description: an inline edit form when the viewer filed this report and it's still open,
    // otherwise read-only text. `content` moves into exactly one branch.
    let description = if can_edit_content {
        view! {
            <ActionForm action=edit>
                <input type="hidden" name="id" value=id />
                <div class="form grid gap-2">
                    <Show when=move || edit_error().is_some()>
                        <Alert variant="destructive">
                            {icon!(icondata::FiAlertCircle)}
                            <AlertTitle>"Could not save"</AlertTitle>
                            <AlertDescription>
                                {move || edit_error().unwrap_or_default()}
                            </AlertDescription>
                        </Alert>
                    </Show>
                    <Label label_for="bug-content">"Description"</Label>
                    <textarea
                        name="content"
                        id="bug-content"
                        rows="6"
                        required="true"
                        class="border rounded-md p-2 bg-transparent text-sm"
                    >
                        {content}
                    </textarea>
                    <p class="text-xs text-gray-500">
                        "You filed this report — expand it with repro steps while it's still open."
                    </p>
                    <Button button_type="submit" class="w-full sm:w-auto sm:justify-self-start">
                        "Save description"
                    </Button>
                </div>
            </ActionForm>
        }
        .into_any()
    } else {
        view! { <p class="whitespace-pre-wrap text-sm">{content}</p> }.into_any()
    };
    let current_status = status.clone();
    let current_type = report_type.clone();
    let kind_line = if suggestion {
        format!("{report_type} · Suggestion")
    } else {
        report_type
    };
    // The reporting character's level and class, or a note if the character has since been deleted.
    let who_line = match (level, class) {
        (Some(l), Some(c)) => format!("Level {l} {}", crate::bug_report::class_name(c)),
        _ => "character no longer exists".to_owned(),
    };
    // A reporter expanding their own description also stamps `updated_at`, so this is the last edit
    // of any kind (triage or reporter), not triage-only.
    let updated_line = (updated_at != 0)
        .then(|| view! { <p class="text-xs text-gray-500">"Last updated " {format_timestamp(updated_at)}</p> });

    view! {
        <Card class="w-full sm:w-2xl">
            <CardHeader>
                <CardTitle>{format!("Bug report #{id}")} " · " {kind_line}</CardTitle>
            </CardHeader>
            <CardContent>
                <div class="grid gap-4">
                    <div class="flex flex-wrap items-center gap-2 text-sm">
                        <span class="font-medium">{character_name}</span>
                        <span class="text-xs text-gray-500">{who_line}</span>
                        <span class="text-xs text-gray-500">"· account " {account_name}</span>
                        {bug_status_badge(&status)}
                        <span class="text-xs text-gray-500">
                            "Filed " {format_timestamp(reported_at)}
                        </span>
                    </div>
                    {updated_line}
                    {description}
                    <details class="rounded-md border p-3">
                        <summary class="cursor-pointer text-xs font-medium text-gray-600">
                            "Context snapshot"
                        </summary>
                        // Cap the height and scroll: the snapshot (esp. with inventory) can be long,
                        // and an unbounded <pre> pushes the collapse toggle off-screen.
                        <pre class="mt-2 max-h-96 overflow-auto text-xs whitespace-pre-wrap">{metadata}</pre>
                    </details>
                </div>
            </CardContent>
        </Card>

        <Card class="w-full sm:w-2xl">
            <CardHeader>
                <CardTitle>"Triage"</CardTitle>
            </CardHeader>
            <CardContent>
                <ActionForm action=triage>
                    <input type="hidden" name="id" value=id />
                    <div class="form grid gap-4">
                        <Show when=move || triage_error().is_some()>
                            <Alert variant="destructive">
                                {icon!(icondata::FiAlertCircle)}
                                <AlertTitle>"Could not update"</AlertTitle>
                                <AlertDescription>
                                    {move || triage_error().unwrap_or_default()}
                                </AlertDescription>
                            </Alert>
                        </Show>
                        <div class="grid gap-2">
                            <Label label_for="bug-status">"Status"</Label>
                            <select
                                name="status"
                                id="bug-status"
                                class="border rounded-md p-2 bg-transparent"
                            >
                                {BUG_STATUSES
                                    .iter()
                                    .map(|s| {
                                        let s: &str = s;
                                        let selected = current_status == s;
                                        view! {
                                            <option value=s selected=selected>
                                                {crate::bug_report::status_label(s)}
                                            </option>
                                        }
                                    })
                                    .collect_view()}
                            </select>
                        </div>
                        <div class="grid gap-2">
                            <Label label_for="bug-category">"Category"</Label>
                            <select
                                name="report_type"
                                id="bug-category"
                                class="border rounded-md p-2 bg-transparent"
                            >
                                {REPORT_TYPES
                                    .iter()
                                    .map(|t| {
                                        let t: &str = t;
                                        let selected = current_type == t;
                                        view! {
                                            <option value=t selected=selected>
                                                {t}
                                            </option>
                                        }
                                    })
                                    .collect_view()}
                            </select>
                        </div>
                        <div class="grid gap-2">
                            <Label label_for="bug-notes">"Notes"</Label>
                            <textarea
                                name="dev_notes"
                                id="bug-notes"
                                rows="3"
                                class="border rounded-md p-2 bg-transparent"
                            >
                                {dev_notes}
                            </textarea>
                        </div>
                        <Button button_type="submit" class="w-full">
                            "Save triage"
                        </Button>
                    </div>
                </ActionForm>
            </CardContent>
            <CardFooter class="flex flex-col items-center gap-2">
                <a href=back_href class="underline-offset-4 hover:underline text-sm">
                    "Back"
                </a>
            </CardFooter>
        </Card>
    }
}

#[cfg(test)]
mod tests {
    use super::{bug_list_query, encode_query_value};

    #[test]
    fn encode_query_value_escapes_reserved_and_keeps_unreserved() {
        // Arrange / Act / Assert — spaces, `&`, `=`, `+`, and `%` are all escaped; unreserved kept.
        assert_eq!(encode_query_value("foo-bar_1.0~"), "foo-bar_1.0~");
        assert_eq!(encode_query_value("a b&c=d+e%"), "a%20b%26c%3Dd%2Be%25");
    }

    #[test]
    fn bug_list_query_omits_defaults() {
        // Assert — empty status/search and page 1 drop out for tidy URLs.
        assert_eq!(bug_list_query("open", "", "", 1), "tab=open");
        assert_eq!(
            bug_list_query("closed", "resolved", "", 3),
            "tab=closed&status=resolved&page=3"
        );
    }

    #[test]
    fn bug_list_query_percent_encodes_the_search() {
        // Assert — a multi-word search is encoded as a single query value (spaces as `%20`).
        assert_eq!(
            bug_list_query("open", "", "foo bar", 1),
            "tab=open&q=foo%20bar"
        );
    }

    #[test]
    fn from_breadcrumb_round_trips_through_one_decode() {
        // Arrange — the list encodes its query string into `from`; the detail page reads `from` after
        // one percent-decode and prepends `?`. Simulate that decode and check the inner query survives.
        let inner = bug_list_query("closed", "wont_fix", "orc raid", 2);
        let from = encode_query_value(&inner);

        // Act — leptos_router percent-decodes the `from` value once.
        let decoded = percent_decode(&from);

        // Assert — we recover exactly the inner query string (its `q` still `%20`-encoded).
        assert_eq!(decoded, inner);
        assert_eq!(decoded, "tab=closed&status=wont_fix&q=orc%20raid&page=2");
    }

    /// Minimal `%XX` percent-decoder mirroring `leptos_router`'s SSR `percent_decode_str` (which does
    /// *not* treat `+` as space), used only to exercise the `from` round-trip in tests.
    fn percent_decode(s: &str) -> String {
        let mut out = Vec::with_capacity(s.len());
        let mut rest = s.as_bytes();
        while let [first, tail @ ..] = rest {
            if *first == b'%'
                && let [hi, lo, after @ ..] = tail
                && let (Some(hi), Some(lo)) =
                    (char::from(*hi).to_digit(16), char::from(*lo).to_digit(16))
            {
                out.push(u8::try_from(hi * 16 + lo).expect("two hex digits fit a byte"));
                rest = after;
            } else {
                out.push(*first);
                rest = tail;
            }
        }
        String::from_utf8(out).expect("valid utf8 in test round-trip")
    }
}
