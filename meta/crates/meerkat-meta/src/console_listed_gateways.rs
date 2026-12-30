//! One Console page that reads other gateways its host lists.
//!
//! Two facts, each at its own gateway:
//!
//! - The gateway that serves the page names the other gateways in its
//!   console configuration file (`[[gateways]]`), and the experience
//!   document carries the list as `gateways` ([`ConsoleListedGateways`]).
//!   The list is an address book: it tells the page where to ask and
//!   grants nothing.
//! - A gateway that is read from another gateway's page lists that page's
//!   origin at launch (`console_allowed_origins`,
//!   [`ConsoleAllowedOrigins`]) and then answers the browser's cross-origin
//!   checks for exactly the listed origins, on the Console's routes.
//!
//! The page asks each gateway directly, with the credentials the browser
//! holds for that gateway. The gateways do not speak to each other, neither
//! learns the other's credentials, and each gateway's own access rules
//! decide what it answers: a request from a listed origin is the request of
//! whoever its credential names at this gateway. A gateway whose access
//! control is off would answer every such request as its one operator, so
//! it refuses a listed origin instead ([`REMOTE_REACH_REFUSED`]).
//!
//! A gateway that lists no origin answers every request as before, and
//! nothing here changes a request with no `Origin` header, with the origin
//! of the gateway's own page, or with an origin that is not listed.
//!
//! The wire is `#/listed_gateways` of the Console contract
//! (`docs/rct/console-rest-sse-contract-v0.6.0.json`).

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::Path;

use axum::body::{Body, BodyDataStream, Bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use futures::StreamExt;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::access::AccessController;

/// The `error` of the refusal a gateway answers a listed origin while its
/// access control is off.
pub const REMOTE_REACH_REFUSED: &str = "remote_reach_refused";

/// The `reason` of [`REMOTE_REACH_REFUSED`]: the gateway has no access
/// controller, or its controller is disabled.
pub const REMOTE_REACH_REFUSED_ACCESS_CONTROL_OFF: &str = "access_control_off";

/// The methods a preflight is answered for: the methods of the Console's
/// routes.
const PREFLIGHT_ALLOW_METHODS: &str = "GET, POST";

/// The request headers a preflight is answered for. `authorization` is not
/// one of them: a listed origin's requests carry the credentials the
/// browser holds for this gateway, and no bearer token of the page's.
const PREFLIGHT_ALLOW_HEADERS: &str = "content-type, last-event-id";

/// How long, in seconds, a browser may keep a preflight's answer.
const PREFLIGHT_MAX_AGE: &str = "600";

/// The `Vary` of a preflight's answer.
const PREFLIGHT_VARY: &str =
    "Origin, Access-Control-Request-Method, Access-Control-Request-Headers";

/// Why a value is no origin a gateway lists.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConsoleOriginError {
    /// A wildcard, `*` alone or inside a pattern: an origin is listed by
    /// name, never all of them.
    Wildcard,
    /// `null`, the origin of a page that has none of its own.
    Null,
    /// The value is not an http or https origin: a scheme, a host and an
    /// optional port, with no white space.
    NotAnOrigin { value: String },
    /// The value carries credentials (`user@host`).
    Credentials { value: String },
    /// The value carries a path; a trailing slash is one.
    Path { value: String },
    /// The value carries a query or a fragment.
    QueryOrFragment { value: String },
    /// The option's value is not a list of strings.
    NotAList,
    /// More origins than a gateway lists.
    TooMany { listed: usize, limit: usize },
}

impl fmt::Display for ConsoleOriginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Wildcard => f.write_str(
                "a wildcard (`*`) is not an origin: each origin is listed by name, such as \
                 https://console.example.com",
            ),
            Self::Null => f.write_str(
                "`null` is not an origin a gateway lists: it is the origin of every page that \
                 has none of its own",
            ),
            Self::NotAnOrigin { value } => write!(
                f,
                "`{value}` is not an http or https origin (scheme, host and optional port, \
                 such as https://console.example.com or http://127.0.0.1:8080)"
            ),
            Self::Credentials { value } => {
                write!(f, "`{value}` carries credentials; an origin has none")
            }
            Self::Path { value } => write!(
                f,
                "`{value}` carries a path; an origin ends after its host and port, without a \
                 trailing slash"
            ),
            Self::QueryOrFragment { value } => {
                write!(
                    f,
                    "`{value}` carries a query or a fragment; an origin has neither"
                )
            }
            Self::NotAList => f.write_str("must be a list of origin strings"),
            Self::TooMany { listed, limit } => {
                write!(f, "lists {listed} origins; a gateway lists at most {limit}")
            }
        }
    }
}

impl std::error::Error for ConsoleOriginError {}

/// `value` as an origin in its serialized form: scheme and host in lower
/// case, a default port left out. Refused when it is anything but an http
/// or https origin written without a path, a query, a fragment or
/// credentials.
fn serialized_origin(value: &str) -> Result<String, ConsoleOriginError> {
    let not_an_origin = || ConsoleOriginError::NotAnOrigin {
        value: value.to_string(),
    };
    // A wildcard in any place: `*` alone, and a pattern such as
    // `https://*.example.com`, which a URL parser would take for a host.
    if value.contains('*') {
        return Err(ConsoleOriginError::Wildcard);
    }
    if value.eq_ignore_ascii_case("null") {
        return Err(ConsoleOriginError::Null);
    }
    if value.is_empty()
        || value
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
    {
        return Err(not_an_origin());
    }
    let Some((scheme, rest)) = value.split_once("://") else {
        return Err(not_an_origin());
    };
    if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")) {
        return Err(not_an_origin());
    }
    // The host and port end where a path, a query or a fragment begins. A
    // backslash begins a path as a slash does: a URL parser reads it so.
    let (authority, after) = match rest.find(['/', '\\', '?', '#']) {
        Some(at) => rest.split_at(at),
        None => (rest, ""),
    };
    if authority.contains('@') {
        return Err(ConsoleOriginError::Credentials {
            value: value.to_string(),
        });
    }
    if after.starts_with(['/', '\\']) {
        return Err(ConsoleOriginError::Path {
            value: value.to_string(),
        });
    }
    if !after.is_empty() {
        return Err(ConsoleOriginError::QueryOrFragment {
            value: value.to_string(),
        });
    }
    if authority.is_empty() || authority.contains('%') {
        return Err(not_an_origin());
    }
    let url = reqwest::Url::parse(value).map_err(|_| not_an_origin())?;
    if url.host_str().is_none_or(str::is_empty) {
        return Err(not_an_origin());
    }
    Ok(url.origin().ascii_serialization())
}

/// The origin of an http or https URL in its serialized form, whatever
/// path the URL carries; `None` for anything else.
fn origin_of_url(url: &str) -> Option<String> {
    let url = reqwest::Url::parse(url.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none_or(str::is_empty) {
        return None;
    }
    Some(url.origin().ascii_serialization())
}

/// The origins a gateway answers cross-origin: the origins of the pages of
/// other gateways that may read this gateway's Console routes
/// (`console_allowed_origins`).
///
/// Each origin is kept in its serialized form (scheme and host in lower
/// case, a default port left out), which is the text a browser sends as a
/// request's `Origin`. The list is empty unless a launch names origins, and
/// a gateway with an empty list answers every request as it did before the
/// list existed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ConsoleAllowedOrigins {
    origins: Vec<String>,
}

impl ConsoleAllowedOrigins {
    /// The most origins a gateway lists.
    pub const MAX: usize = 32;

    /// No origin: every request is answered as before.
    pub fn none() -> Self {
        Self::default()
    }

    /// The origins `origins` names, each an http or https origin (scheme,
    /// host, optional port) with no path, query, fragment or credentials,
    /// written without a trailing slash. An origin named twice is listed
    /// once.
    ///
    /// # Errors
    /// [`ConsoleOriginError`] for the first value outside that form, and
    /// for more than [`Self::MAX`] values.
    pub fn parse<I, S>(origins: I) -> Result<Self, ConsoleOriginError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut listed: Vec<String> = Vec::new();
        let mut named = 0usize;
        for origin in origins {
            named += 1;
            let origin = serialized_origin(origin.as_ref())?;
            if !listed.contains(&origin) {
                listed.push(origin);
            }
        }
        if named > Self::MAX {
            return Err(ConsoleOriginError::TooMany {
                listed: named,
                limit: Self::MAX,
            });
        }
        Ok(Self { origins: listed })
    }

    /// The origins of a launch option's JSON value: an absent value and
    /// `null` list none, a list of strings is read as [`Self::parse`]
    /// reads it.
    ///
    /// # Errors
    /// [`ConsoleOriginError::NotAList`] for any other value, and what
    /// [`Self::parse`] refuses.
    pub fn from_json(value: Option<&Value>) -> Result<Self, ConsoleOriginError> {
        let entries = match value {
            None | Some(Value::Null) => return Ok(Self::none()),
            Some(Value::Array(entries)) => entries,
            Some(_) => return Err(ConsoleOriginError::NotAList),
        };
        let origins = entries
            .iter()
            .map(|entry| entry.as_str().ok_or(ConsoleOriginError::NotAList))
            .collect::<Result<Vec<&str>, ConsoleOriginError>>()?;
        Self::parse(origins)
    }

    /// Whether no origin is listed.
    pub fn is_empty(&self) -> bool {
        self.origins.is_empty()
    }

    /// How many origins are listed.
    pub fn len(&self) -> usize {
        self.origins.len()
    }

    /// The listed origins, in their serialized form and in the order the
    /// launch named them.
    pub fn iter(&self) -> impl Iterator<Item = &str> + '_ {
        self.origins.iter().map(String::as_str)
    }

    /// Whether `origin`, the text of a request's `Origin` header, is a
    /// listed origin: it is compared as text with the listed origins in
    /// their serialized form.
    pub fn lists(&self, origin: &str) -> bool {
        self.origins.iter().any(|listed| listed == origin)
    }
}

/// Why a host's list of gateways is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConsoleListedGatewaysError {
    /// The console configuration file could not be read.
    Io(String),
    /// The file's `[[gateways]]` tables could not be read as the members
    /// of a list.
    Toml(String),
    /// A gateway's id is outside its form.
    Id { id: String },
    /// Two gateways of the list share an id.
    RepeatedId { id: String },
    /// Two gateways of the list share a base URL: `id` is the later one.
    RepeatedBaseUrl { id: String, base_url: String },
    /// A gateway's name is outside its form.
    Name { id: String },
    /// A gateway's base URL is no origin.
    BaseUrl {
        id: String,
        error: ConsoleOriginError,
    },
    /// A gateway's base URL is the origin of the gateway that serves the
    /// list.
    OwnOrigin { id: String, base_url: String },
    /// More gateways than a host lists.
    TooMany { listed: usize, limit: usize },
}

impl fmt::Display for ConsoleListedGatewaysError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) | Self::Toml(error) => f.write_str(error),
            Self::Id { id } => write!(
                f,
                "gateway id `{id}` must be 1 to {} characters of a-z, 0-9 and '-', the first a \
                 letter or a digit",
                ListedGateway::MAX_ID_CHARACTERS
            ),
            Self::RepeatedId { id } => {
                write!(
                    f,
                    "gateway id `{id}` is listed twice; an id names one gateway"
                )
            }
            Self::RepeatedBaseUrl { id, base_url } => write!(
                f,
                "gateway `{id}`: base_url `{base_url}` is listed twice; a gateway is listed \
                 once"
            ),
            Self::Name { id } => write!(
                f,
                "gateway `{id}` needs a name of 1 to {} characters",
                ListedGateway::MAX_NAME_CHARACTERS
            ),
            Self::BaseUrl { id, error } => write!(f, "gateway `{id}`: base_url {error}"),
            Self::OwnOrigin { id, base_url } => write!(
                f,
                "gateway `{id}`: base_url `{base_url}` is this gateway's own origin; the list \
                 names the other gateways its Console reads"
            ),
            Self::TooMany { listed, limit } => {
                write!(f, "lists {listed} gateways; a host lists at most {limit}")
            }
        }
    }
}

impl std::error::Error for ConsoleListedGatewaysError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::BaseUrl { error, .. } => Some(error),
            Self::Io(_)
            | Self::Toml(_)
            | Self::Id { .. }
            | Self::RepeatedId { .. }
            | Self::RepeatedBaseUrl { .. }
            | Self::Name { .. }
            | Self::OwnOrigin { .. }
            | Self::TooMany { .. } => None,
        }
    }
}

/// One gateway a host lists for its Console page: where the page asks
/// (`base_url`), the name a person reads, and the page's own key for it
/// (`id`, which no request carries).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ListedGateway {
    id: String,
    name: String,
    base_url: String,
}

impl ListedGateway {
    /// The most characters of an id.
    pub const MAX_ID_CHARACTERS: usize = 32;
    /// The most characters of a name.
    pub const MAX_NAME_CHARACTERS: usize = 80;

    /// A listed gateway. `id` is 1 to 32 characters of a-z, 0-9 and '-',
    /// the first a letter or a digit; `name` is 1 to 80 characters;
    /// `base_url` is an http or https origin with no path, query, fragment
    /// or credentials, written without a trailing slash, and is kept in its
    /// serialized form.
    ///
    /// # Errors
    /// [`ConsoleListedGatewaysError`] for a member outside its form.
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        base_url: &str,
    ) -> Result<Self, ConsoleListedGatewaysError> {
        let id = id.into();
        let name = name.into();
        let id_in_form = (1..=Self::MAX_ID_CHARACTERS).contains(&id.len())
            && id
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
            && !id.starts_with('-');
        if !id_in_form {
            return Err(ConsoleListedGatewaysError::Id { id });
        }
        if !(1..=Self::MAX_NAME_CHARACTERS).contains(&name.chars().count()) {
            return Err(ConsoleListedGatewaysError::Name { id });
        }
        let base_url = match serialized_origin(base_url) {
            Ok(base_url) => base_url,
            Err(error) => return Err(ConsoleListedGatewaysError::BaseUrl { id, error }),
        };
        Ok(Self { id, name, base_url })
    }

    /// The page's key for the gateway.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The name a person reads.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The gateway's origin, in its serialized form.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }
}

/// The `[[gateways]]` tables of a console configuration file. Every other
/// table of the file is another reader's.
#[derive(Debug, Deserialize)]
struct ConsoleFileGateways {
    #[serde(default)]
    gateways: Vec<ConsoleFileGateway>,
}

/// One `[[gateways]]` table.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ConsoleFileGateway {
    id: String,
    name: String,
    base_url: String,
}

/// The gateways a host lists for its Console page, which the experience
/// document carries as `gateways`. The list is the host's declaration, the
/// same for every caller: it tells the page where to ask and grants
/// nothing. A host that lists none serves no `gateways` key.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ConsoleListedGateways {
    gateways: Vec<ListedGateway>,
}

impl ConsoleListedGateways {
    /// The most gateways a host lists.
    pub const MAX: usize = 16;

    /// No gateway: the experience document carries no `gateways` key.
    pub fn none() -> Self {
        Self::default()
    }

    /// The list of `gateways`, in their order.
    ///
    /// # Errors
    /// [`ConsoleListedGatewaysError::RepeatedId`] when two share an id,
    /// [`ConsoleListedGatewaysError::RepeatedBaseUrl`] when two share a
    /// base URL in its serialized form, and
    /// [`ConsoleListedGatewaysError::TooMany`] past [`Self::MAX`].
    pub fn new<I>(gateways: I) -> Result<Self, ConsoleListedGatewaysError>
    where
        I: IntoIterator<Item = ListedGateway>,
    {
        let mut listed: Vec<ListedGateway> = Vec::new();
        for gateway in gateways {
            if listed.iter().any(|other| other.id == gateway.id) {
                return Err(ConsoleListedGatewaysError::RepeatedId { id: gateway.id });
            }
            if listed
                .iter()
                .any(|other| other.base_url == gateway.base_url)
            {
                return Err(ConsoleListedGatewaysError::RepeatedBaseUrl {
                    id: gateway.id,
                    base_url: gateway.base_url,
                });
            }
            listed.push(gateway);
        }
        if listed.len() > Self::MAX {
            return Err(ConsoleListedGatewaysError::TooMany {
                listed: listed.len(),
                limit: Self::MAX,
            });
        }
        Ok(Self { gateways: listed })
    }

    /// The gateways the `[[gateways]]` tables of a console configuration
    /// file's text list; a text without such a table lists none. The other
    /// tables of the file are not read here.
    ///
    /// # Errors
    /// [`ConsoleListedGatewaysError`] for tables that are not the members
    /// of a list, a member outside its form, a repeated id, a repeated base
    /// URL, and more gateways than [`Self::MAX`].
    pub fn from_console_config_toml(toml_text: &str) -> Result<Self, ConsoleListedGatewaysError> {
        let file: ConsoleFileGateways = toml::from_str(toml_text).map_err(|error| {
            ConsoleListedGatewaysError::Toml(format!("console configuration TOML: {error}"))
        })?;
        let gateways = file
            .gateways
            .into_iter()
            .map(|gateway| ListedGateway::new(gateway.id, gateway.name, &gateway.base_url))
            .collect::<Result<Vec<ListedGateway>, ConsoleListedGatewaysError>>()?;
        Self::new(gateways)
    }

    /// [`Self::from_console_config_toml`] of the file at `path`.
    ///
    /// # Errors
    /// [`ConsoleListedGatewaysError::Io`] when the file cannot be read, and
    /// what [`Self::from_console_config_toml`] refuses.
    pub fn from_console_config_path(
        path: impl AsRef<Path>,
    ) -> Result<Self, ConsoleListedGatewaysError> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path).map_err(|error| {
            ConsoleListedGatewaysError::Io(format!("failed to read {}: {error}", path.display()))
        })?;
        Self::from_console_config_toml(&text)
    }

    /// The list, refused when it names the gateway that serves it: the
    /// gateway whose listener is bound to `listen` and whose launch
    /// declares `public_base_url`. Its own origins are the loopback names
    /// with the listener's port, the address the listener is bound to, and
    /// the origin of the public base URL.
    ///
    /// # Errors
    /// [`ConsoleListedGatewaysError::OwnOrigin`] for the first gateway of
    /// the list whose base URL is one of them.
    pub fn refusing_own_origin(
        self,
        listen: SocketAddr,
        public_base_url: Option<&str>,
    ) -> Result<Self, ConsoleListedGatewaysError> {
        if self.gateways.is_empty() {
            return Ok(self);
        }
        let own = own_origins(listen, public_base_url);
        match self
            .gateways
            .iter()
            .find(|gateway| own.contains(&gateway.base_url))
        {
            Some(gateway) => Err(ConsoleListedGatewaysError::OwnOrigin {
                id: gateway.id.clone(),
                base_url: gateway.base_url.clone(),
            }),
            None => Ok(self),
        }
    }

    /// Whether no gateway is listed.
    pub fn is_empty(&self) -> bool {
        self.gateways.is_empty()
    }

    /// How many gateways are listed.
    pub fn len(&self) -> usize {
        self.gateways.len()
    }

    /// The listed gateways, in the order the host listed them.
    pub fn iter(&self) -> impl Iterator<Item = &ListedGateway> + '_ {
        self.gateways.iter()
    }

    /// Write the list into an experience document as its `gateways` key. A
    /// host that lists none writes nothing.
    pub(crate) fn attach_to(&self, experience: &mut Value) {
        if self.gateways.is_empty() {
            return;
        }
        if let Some(object) = experience.as_object_mut() {
            object.insert(
                "gateways".to_string(),
                Value::Array(
                    self.gateways
                        .iter()
                        .map(|gateway| {
                            json!({
                                "id": gateway.id,
                                "name": gateway.name,
                                "base_url": gateway.base_url,
                            })
                        })
                        .collect(),
                ),
            );
        }
    }
}

/// The origins the Console page of a gateway is opened at, as far as the
/// gateway knows them: the loopback names with its listener's port, the
/// address the listener is bound to (unless it binds every interface), and
/// the origin of the public base URL its launch declares.
fn own_origins(listen: SocketAddr, public_base_url: Option<&str>) -> Vec<String> {
    let port = listen.port();
    let mut own: Vec<String> = Vec::new();
    let mut add = |origin: Option<String>| {
        if let Some(origin) = origin
            && !own.contains(&origin)
        {
            own.push(origin);
        }
    };
    add(origin_of_url(&format!("http://localhost:{port}")));
    for loopback in [
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
    ] {
        add(origin_of_url(&format!(
            "http://{}",
            SocketAddr::new(loopback, port)
        )));
    }
    if !listen.ip().is_unspecified() {
        add(origin_of_url(&format!("http://{listen}")));
    }
    add(public_base_url.and_then(origin_of_url));
    own
}

/// What the Console's routes read to answer a listed origin: the origins
/// the launch lists, and the gateway's access controller as the routes hold
/// it.
#[derive(Clone)]
struct ListedOriginsDoor {
    allowed: ConsoleAllowedOrigins,
    access: Option<AccessController>,
}

/// The routes of `router`, answering the origins `allowed` lists: a
/// preflight from one is answered here, a request from one is answered by
/// its route with the headers that let the asking page read the answer, and
/// while access control is off (`access` is absent or disabled) it is
/// refused before its route runs. A request with no `Origin`, with the
/// origin of the gateway's own page, or with an origin that is not listed
/// reaches its route untouched.
///
/// With no listed origin `router` is returned as it is. A route added to
/// the returned router afterwards is outside this layer.
pub(crate) fn answering_listed_origins<S>(
    router: Router<S>,
    allowed: &ConsoleAllowedOrigins,
    access: Option<&AccessController>,
) -> Router<S>
where
    S: Clone + Send + Sync + 'static,
{
    if allowed.is_empty() {
        return router;
    }
    router.route_layer(axum::middleware::from_fn_with_state(
        ListedOriginsDoor {
            allowed: allowed.clone(),
            access: access.cloned(),
        },
        answer_listed_origin,
    ))
}

async fn answer_listed_origin(
    State(door): State<ListedOriginsDoor>,
    request: Request,
    next: Next,
) -> Response {
    let Some(origin) = listed_origin(&door.allowed, &request) else {
        return next.run(request).await;
    };
    // A preflight carries no credential and no route runs for it: it is
    // answered whether access control is on or off.
    if request.method() == Method::OPTIONS
        && request
            .headers()
            .contains_key(header::ACCESS_CONTROL_REQUEST_METHOD)
    {
        return preflight_answer(&origin);
    }
    // The revision is watched from before the access state is read, so a
    // stream this request opens ends for a change made at any time after
    // that read.
    let watched = door
        .access
        .as_ref()
        .map(|access| (access.clone(), access.subscribe_revision()));
    let Some((access, revision)) = watched.filter(|(access, _)| access.enabled()) else {
        return readable_by(remote_reach_refused(), &origin);
    };
    let response = next.run(request).await;
    readable_by(
        ending_when_access_control_is_off(response, access, revision),
        &origin,
    )
}

/// The `Origin` of a request when it is a listed origin, as the header
/// carries it. A request with no `Origin`, with more than one, with the
/// origin of the gateway's own page, or with an origin that is not listed
/// (`null` included) has none.
fn listed_origin(allowed: &ConsoleAllowedOrigins, request: &Request) -> Option<HeaderValue> {
    let headers = request.headers();
    let mut origins = headers.get_all(header::ORIGIN).iter();
    let origin = origins.next()?;
    if origins.next().is_some() {
        return None;
    }
    let text = origin.to_str().ok()?;
    if is_own_origin(text, headers.get(header::HOST)) || is_own_public_origin(text, request) {
        return None;
    }
    allowed.lists(text).then(|| origin.clone())
}

/// Streamable HTTP requires active Origin validation even for requests
/// without a CORS preflight. Token management never admits a listed site.
pub(crate) fn mcp_origin_allowed(
    headers: &axum::http::HeaderMap,
    served: Option<&crate::gateway_composition::ServedHosts>,
    listed: Option<&ConsoleAllowedOrigins>,
) -> bool {
    let mut origins = headers.get_all(header::ORIGIN).iter();
    let Some(value) = origins.next() else {
        return true;
    };
    let Ok(origin) = value.to_str() else {
        return false;
    };
    origins.next().is_none()
        && serialized_origin(origin).is_ok()
        && (is_own_origin(origin, headers.get(header::HOST))
            || served.and_then(crate::gateway_composition::ServedHosts::public_origin)
                == Some(origin)
            || listed.is_some_and(|allowed| allowed.lists(origin)))
}

/// Whether `origin` is the origin of the public base URL the launch
/// declares for this gateway's listener: the origin of the gateway's own
/// page as a browser names it when a front serves the page under that URL
/// and hands the request on with another `Host`. The listener records the
/// URL on every request it serves
/// ([`crate::gateway_composition::ServedHosts`]); a request served without
/// that record has no such origin.
fn is_own_public_origin(origin: &str, request: &Request) -> bool {
    request
        .extensions()
        .get::<crate::gateway_composition::ServedHosts>()
        .and_then(crate::gateway_composition::ServedHosts::public_origin)
        == Some(origin)
}

/// Whether `origin` is the origin of the page this request's `Host` serves:
/// its host and its port are those of the `Host` header. Two gateways on
/// one host differ by their port alone, so the port is compared too; a
/// `Host` without a port names the default port of the origin's scheme, and
/// so does an origin without one.
fn is_own_origin(origin: &str, host: Option<&HeaderValue>) -> bool {
    let Some(host) = host.and_then(|host| host.to_str().ok()) else {
        return false;
    };
    let Ok(origin) = reqwest::Url::parse(origin) else {
        return false;
    };
    let default_port = match origin.scheme() {
        "http" => 80,
        "https" => 443,
        _ => return false,
    };
    let Some(origin_host) = origin.host_str() else {
        return false;
    };
    let (host_name, host_port) = host_and_port(host);
    comparable_host_name(origin_host) == host_name
        && host_port.unwrap_or(default_port) == origin.port().unwrap_or(default_port)
}

/// The host name and the port of a `Host` header's value.
fn host_and_port(authority: &str) -> (String, Option<u16>) {
    let authority = authority.trim();
    if let Some(bracketed) = authority.strip_prefix('[') {
        // An IPv6 literal, with or without a port: `[::1]`, `[::1]:8080`.
        let (address, rest) = bracketed.split_once(']').unwrap_or((bracketed, ""));
        let port = rest.strip_prefix(':').and_then(|port| port.parse().ok());
        return (comparable_host_name(address), port);
    }
    match authority.rsplit_once(':') {
        Some((name, port))
            if !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()) =>
        {
            (comparable_host_name(name), port.parse().ok())
        }
        _ => (comparable_host_name(authority), None),
    }
}

/// A host name as two of them are compared: in lower case, without the
/// brackets of an IPv6 literal and without a trailing dot.
fn comparable_host_name(name: &str) -> String {
    name.trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

/// The answer of a preflight from the listed origin `origin`.
fn preflight_answer(origin: &HeaderValue) -> Response {
    let mut response = StatusCode::NO_CONTENT.into_response();
    let headers = response.headers_mut();
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin.clone());
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
        HeaderValue::from_static("true"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static(PREFLIGHT_ALLOW_METHODS),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static(PREFLIGHT_ALLOW_HEADERS),
    );
    headers.insert(
        header::ACCESS_CONTROL_MAX_AGE,
        HeaderValue::from_static(PREFLIGHT_MAX_AGE),
    );
    headers.insert(header::VARY, HeaderValue::from_static(PREFLIGHT_VARY));
    response
}

/// `response` with the headers that let the page of the listed origin
/// `origin` read it. The origin is named, never the wildcard, and `Vary`
/// names `Origin` beside whatever the route's answer varies by.
fn readable_by(mut response: Response, origin: &HeaderValue) -> Response {
    let headers = response.headers_mut();
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin.clone());
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
        HeaderValue::from_static("true"),
    );
    headers.append(header::VARY, HeaderValue::from_static("Origin"));
    response
}

/// The refusal of a request from a listed origin while access control is
/// off. Every route answers this form, the RPC routes too.
fn remote_reach_refused() -> Response {
    (
        StatusCode::FORBIDDEN,
        Json::<Value>(json!({
            "error": REMOTE_REACH_REFUSED,
            "reason": REMOTE_REACH_REFUSED_ACCESS_CONTROL_OFF,
            "message": "this gateway answers the Console page of another gateway only while \
                        its access control is on; switch access control on at this gateway, \
                        or open this gateway's own Console",
        })),
    )
        .into_response()
}

/// `response`, whose stream ends when access control is switched off: a
/// stream opened from a listed origin does not outlive the state that
/// admitted it. No event is written; the request that opens the stream
/// again is answered the refusal. An answer that is no event stream is
/// returned as it is.
fn ending_when_access_control_is_off(
    response: Response,
    access: AccessController,
    mut revision: watch::Receiver<u64>,
) -> Response {
    let is_event_stream = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("text/event-stream"));
    if !is_event_stream {
        return response;
    }
    let (parts, body) = response.into_parts();
    let mut frames = body.into_data_stream();
    let body = Body::from_stream(async_stream::stream! {
        while let Some(frame) =
            next_frame_while_access_control_is_on(&mut frames, &access, &mut revision).await
        {
            yield frame;
        }
    });
    Response::from_parts(parts, body)
}

/// The next frame of a stream opened from a listed origin; `None` once the
/// stream ends, and once access control is switched off, which ends it. A
/// change that leaves access control on ends nothing, and an owner that is
/// gone admits nothing more.
async fn next_frame_while_access_control_is_on(
    frames: &mut BodyDataStream,
    access: &AccessController,
    revision: &mut watch::Receiver<u64>,
) -> Option<Result<Bytes, axum::Error>> {
    loop {
        tokio::select! {
            biased;
            changed = revision.changed() => {
                if changed.is_err() || !access.enabled() {
                    return None;
                }
            }
            frame = frames.next() => return frame,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use axum::routing::{get, post};
    use tower::ServiceExt;

    use super::*;

    /// The origin of another gateway's Console page, which the rows list.
    const LISTED: &str = "https://console.example.com";
    /// The host the rows' requests name.
    const GATEWAY: &str = "gateway.example.com";

    /// An access controller with access control on.
    fn enforcing() -> AccessController {
        AccessController::new(crate::access::AccessControlConfig {
            enabled: true,
            admins: vec!["root@example.test".to_string()],
            ..crate::access::AccessControlConfig::default()
        })
        .expect("an access configuration that names an administrator")
    }

    /// Two routes that count their runs, a read and a write. The read's
    /// answer varies by `Accept`.
    fn routes(runs: &Arc<AtomicUsize>) -> Router {
        let read_runs = Arc::clone(runs);
        let write_runs = Arc::clone(runs);
        Router::new()
            .route(
                "/read",
                get(move || {
                    let runs = Arc::clone(&read_runs);
                    async move {
                        runs.fetch_add(1, Ordering::SeqCst);
                        ([(header::VARY, "Accept")], "read")
                    }
                }),
            )
            .route(
                "/write",
                post(move || {
                    let runs = Arc::clone(&write_runs);
                    async move {
                        runs.fetch_add(1, Ordering::SeqCst);
                        (StatusCode::UNAUTHORIZED, "the route's own refusal")
                    }
                }),
            )
    }

    /// [`routes`] under the layer, with `LISTED` the one listed origin.
    fn door(access: Option<&AccessController>, runs: &Arc<AtomicUsize>) -> Router {
        answering_listed_origins(
            routes(runs),
            &ConsoleAllowedOrigins::parse([LISTED]).expect("a listed origin"),
            access,
        )
    }

    /// One request to `door`, with the `Host` of the gateway and the given
    /// `Origin`, as a preflight for `method` when `preflight` says so.
    fn request(method: &str, path: &str, origin: Option<&str>, preflight: bool) -> Request {
        let mut request = axum::http::Request::builder()
            .method(if preflight { "OPTIONS" } else { method })
            .uri(path)
            .header(header::HOST, GATEWAY);
        if let Some(origin) = origin {
            request = request.header(header::ORIGIN, origin);
        }
        if preflight {
            request = request.header(header::ACCESS_CONTROL_REQUEST_METHOD, method);
        }
        request.body(Body::empty()).expect("a request")
    }

    /// An answer's status, its header lines in order of name, and its body.
    async fn answer(
        door: &Router,
        request: Request,
    ) -> (StatusCode, Vec<(String, String)>, String) {
        let response = door.clone().oneshot(request).await.expect("an answer");
        let status = response.status();
        let mut headers: Vec<(String, String)> = response
            .headers()
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_string(),
                    value.to_str().expect("a text header").to_string(),
                )
            })
            .collect();
        headers.sort();
        let body = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("a body");
        (
            status,
            headers,
            String::from_utf8(body.to_vec()).expect("a text body"),
        )
    }

    fn line(name: &str, value: &str) -> (String, String) {
        (name.to_string(), value.to_string())
    }

    /// The preflight of a listed origin is answered 204 with exactly the six
    /// headers of the contract, whether access control is on, disabled or
    /// absent, and no route runs for it. Beside the six the answer carries
    /// only what the route answers every `OPTIONS` request with (the methods
    /// it serves and the length of its empty body), which the preflight of
    /// an origin that is not listed is answered too.
    #[tokio::test]
    async fn a_listed_origins_preflight_is_answered_with_exactly_its_headers() {
        let disabled = AccessController::disabled();
        let enforcing = enforcing();
        for (access, state) in [
            (Some(&enforcing), "on"),
            (Some(&disabled), "disabled"),
            (None, "absent"),
        ] {
            let runs = Arc::new(AtomicUsize::new(0));
            let door = door(access, &runs);
            for (method, path) in [("GET", "/read"), ("POST", "/write")] {
                let (unlisted, of_the_route, _) = answer(
                    &door,
                    request(method, path, Some("https://other.example.com"), true),
                )
                .await;
                assert_eq!(
                    unlisted,
                    StatusCode::METHOD_NOT_ALLOWED,
                    "access control {state}: {method} {path}"
                );
                assert!(
                    of_the_route
                        .iter()
                        .all(|(name, _)| !name.starts_with("access-control-") && name != "vary"),
                    "access control {state}: {method} {path}: {of_the_route:?}"
                );
                let mut headers = vec![
                    line("access-control-allow-credentials", "true"),
                    line(
                        "access-control-allow-headers",
                        "content-type, last-event-id",
                    ),
                    line("access-control-allow-methods", "GET, POST"),
                    line("access-control-allow-origin", LISTED),
                    line("access-control-max-age", "600"),
                    line(
                        "vary",
                        "Origin, Access-Control-Request-Method, Access-Control-Request-Headers",
                    ),
                ];
                headers.extend(of_the_route);
                headers.sort();
                assert_eq!(
                    answer(&door, request(method, path, Some(LISTED), true)).await,
                    (StatusCode::NO_CONTENT, headers, String::new()),
                    "access control {state}: {method} {path}"
                );
            }
            assert_eq!(runs.load(Ordering::SeqCst), 0, "access control {state}");
        }
    }

    /// While access control is on, a request from a listed origin is
    /// answered by its route as any request is, whatever the route answers,
    /// with the two headers that let the asking page read it: the origin by
    /// name, never the wildcard, and `Vary` naming `Origin` beside what the
    /// route's answer varies by.
    #[tokio::test]
    async fn a_listed_origins_request_is_answered_by_its_route_and_readable() {
        let access = enforcing();
        let runs = Arc::new(AtomicUsize::new(0));
        let door = door(Some(&access), &runs);

        let (status, headers, body) =
            answer(&door, request("GET", "/read", Some(LISTED), false)).await;
        assert_eq!((status, body.as_str()), (StatusCode::OK, "read"));
        for readable in [
            line("access-control-allow-origin", LISTED),
            line("access-control-allow-credentials", "true"),
            line("vary", "Accept"),
            line("vary", "Origin"),
        ] {
            assert!(headers.contains(&readable), "{readable:?}: {headers:?}");
        }
        assert!(
            headers.iter().all(|(_, value)| value != "*"),
            "the wildcard is never sent: {headers:?}"
        );
        assert_eq!(runs.load(Ordering::SeqCst), 1);

        // The route's own refusal is the answer, readable too.
        let (status, headers, body) =
            answer(&door, request("POST", "/write", Some(LISTED), false)).await;
        assert_eq!(
            (status, body.as_str()),
            (StatusCode::UNAUTHORIZED, "the route's own refusal")
        );
        assert!(headers.contains(&line("access-control-allow-origin", LISTED)));
        assert!(headers.contains(&line("access-control-allow-credentials", "true")));
        assert_eq!(runs.load(Ordering::SeqCst), 2);

        // An `OPTIONS` request that asks for no method is no preflight: it is
        // a request like any other, answered by its route (which serves no
        // `OPTIONS`) and readable too.
        let (status, headers, _) =
            answer(&door, request("OPTIONS", "/read", Some(LISTED), false)).await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
        assert!(headers.contains(&line("access-control-allow-origin", LISTED)));
        assert!(
            headers
                .iter()
                .all(|(name, _)| name != "access-control-allow-methods"),
            "{headers:?}"
        );
        assert_eq!(runs.load(Ordering::SeqCst), 2);
    }

    /// An answer names the origin that asked, whichever of the origins the
    /// launch lists it is: the preflight's answer, a route's answer while
    /// access control is on and the refusal while it is off each carry that
    /// one origin and no other the launch lists.
    #[tokio::test]
    async fn an_answer_names_the_listed_origin_that_asked() {
        const LISTED_ORIGINS: [&str; 3] =
            [LISTED, "https://west.example.com", "http://127.0.0.1:9100"];
        let allowed = ConsoleAllowedOrigins::parse(LISTED_ORIGINS).expect("three listed origins");
        let enforcing = enforcing();
        for (access, refused) in [(Some(&enforcing), false), (None, true)] {
            let runs = Arc::new(AtomicUsize::new(0));
            let door = answering_listed_origins(routes(&runs), &allowed, access);
            for asking in LISTED_ORIGINS {
                for preflight in [true, false] {
                    let (status, headers, _) =
                        answer(&door, request("GET", "/read", Some(asking), preflight)).await;
                    let expected = if preflight {
                        StatusCode::NO_CONTENT
                    } else if refused {
                        StatusCode::FORBIDDEN
                    } else {
                        StatusCode::OK
                    };
                    assert_eq!(
                        status, expected,
                        "{asking}: preflight {preflight}, refused {refused}"
                    );
                    let named: Vec<&str> = headers
                        .iter()
                        .filter(|(name, _)| name == "access-control-allow-origin")
                        .map(|(_, value)| value.as_str())
                        .collect();
                    assert_eq!(
                        named,
                        [asking],
                        "preflight {preflight}, refused {refused}: {headers:?}"
                    );
                }
            }
            let routes_run = if refused { 0 } else { LISTED_ORIGINS.len() };
            assert_eq!(runs.load(Ordering::SeqCst), routes_run, "refused {refused}");
        }
    }

    /// While access control is off (no controller, or a disabled one) a
    /// request from a listed origin is refused before its route runs: 403
    /// with the refusal's three members and the headers that let the page
    /// read it. The preflight is still answered.
    #[tokio::test]
    async fn a_listed_origin_is_refused_while_access_control_is_off() {
        let disabled = AccessController::disabled();
        for (access, state) in [(None, "absent"), (Some(&disabled), "disabled")] {
            let runs = Arc::new(AtomicUsize::new(0));
            let door = door(access, &runs);
            for (method, path) in [("GET", "/read"), ("POST", "/write")] {
                let (status, headers, body) =
                    answer(&door, request(method, path, Some(LISTED), false)).await;
                let refusal: Value = serde_json::from_str(&body).expect("a JSON refusal");
                assert_eq!(
                    (
                        status,
                        refusal["error"].as_str(),
                        refusal["reason"].as_str(),
                        refusal["message"].is_string(),
                        refusal.as_object().map(serde_json::Map::len),
                    ),
                    (
                        StatusCode::FORBIDDEN,
                        Some("remote_reach_refused"),
                        Some("access_control_off"),
                        true,
                        Some(3),
                    ),
                    "access control {state}: {method} {path}: {body}"
                );
                for readable in [
                    line("access-control-allow-origin", LISTED),
                    line("access-control-allow-credentials", "true"),
                    line("vary", "Origin"),
                ] {
                    assert!(headers.contains(&readable), "{readable:?}: {headers:?}");
                }
            }
            assert_eq!(
                runs.load(Ordering::SeqCst),
                0,
                "access control {state}: no route ran"
            );
            let (status, _, _) = answer(&door, request("GET", "/read", Some(LISTED), true)).await;
            assert_eq!(status, StatusCode::NO_CONTENT, "access control {state}");
            // An `OPTIONS` request that asks for no method is no preflight:
            // it is refused as any request is.
            let (status, _, _) =
                answer(&door, request("OPTIONS", "/read", Some(LISTED), false)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "access control {state}");
        }
    }

    /// A request with no `Origin`, with the origin of the gateway's own
    /// page, with an origin that is not listed, with `null`, or with two
    /// origins reaches its route untouched: the route's answer, and none of
    /// the layer's headers, whether access control is on or off. A
    /// preflight from such an origin is not answered here either.
    #[tokio::test]
    async fn every_other_request_reaches_its_route_untouched() {
        let enforcing = enforcing();
        for access in [Some(&enforcing), None] {
            let runs = Arc::new(AtomicUsize::new(0));
            let door = door(access, &runs);
            let plain = (
                StatusCode::OK,
                vec![
                    line("content-length", "4"),
                    line("content-type", "text/plain; charset=utf-8"),
                    line("vary", "Accept"),
                ],
                "read".to_string(),
            );
            let own = format!("https://{GATEWAY}");
            for origin in [
                None,
                Some(own.as_str()),
                Some("https://other.example.com"),
                Some("https://console.example.com:8443"),
                Some("http://console.example.com"),
                Some("null"),
            ] {
                assert_eq!(
                    answer(&door, request("GET", "/read", origin, false)).await,
                    plain,
                    "{origin:?}"
                );
            }
            let mut two_origins = request("GET", "/read", Some(LISTED), false);
            two_origins
                .headers_mut()
                .append(header::ORIGIN, HeaderValue::from_static(LISTED));
            assert_eq!(answer(&door, two_origins).await, plain, "two origins");
            assert_eq!(runs.load(Ordering::SeqCst), 7);

            let (status, headers, _) = answer(
                &door,
                request("GET", "/read", Some("https://other.example.com"), true),
            )
            .await;
            assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
            assert!(
                headers
                    .iter()
                    .all(|(name, _)| !name.starts_with("access-control-")),
                "{headers:?}"
            );
        }
    }

    /// With no listed origin the router is the router it was given: a
    /// request from any origin reaches its route untouched, and no
    /// preflight is answered.
    #[tokio::test]
    async fn a_gateway_that_lists_no_origin_answers_as_before() {
        let runs = Arc::new(AtomicUsize::new(0));
        let read_runs = Arc::clone(&runs);
        let router = Router::new().route(
            "/read",
            get(move || {
                let runs = Arc::clone(&read_runs);
                async move {
                    runs.fetch_add(1, Ordering::SeqCst);
                    "read"
                }
            }),
        );
        let door = answering_listed_origins(router, &ConsoleAllowedOrigins::none(), None);
        let (status, headers, body) =
            answer(&door, request("GET", "/read", Some(LISTED), false)).await;
        assert_eq!((status, body.as_str()), (StatusCode::OK, "read"));
        assert!(
            headers
                .iter()
                .all(|(name, _)| !name.starts_with("access-control-") && name != "vary"),
            "{headers:?}"
        );
        let (status, _, _) = answer(&door, request("GET", "/read", Some(LISTED), true)).await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }

    /// The origin of the gateway's own page is answered as before even when
    /// the launch lists it: its route runs while access control is off, and
    /// the answer carries none of the layer's headers. The same host on
    /// another port is another gateway's page: a listed origin, refused
    /// while access control is off.
    #[tokio::test]
    async fn the_gateways_own_page_is_answered_as_before_when_its_origin_is_listed() {
        let own = format!("https://{GATEWAY}");
        let another_port = format!("https://{GATEWAY}:8443");
        let runs = Arc::new(AtomicUsize::new(0));
        let door = answering_listed_origins(
            routes(&runs),
            &ConsoleAllowedOrigins::parse([own.as_str(), another_port.as_str()])
                .expect("two listed origins"),
            None,
        );

        let (status, headers, body) =
            answer(&door, request("GET", "/read", Some(&own), false)).await;
        assert_eq!((status, body.as_str()), (StatusCode::OK, "read"));
        assert!(
            headers
                .iter()
                .all(|(name, _)| !name.starts_with("access-control-")),
            "{headers:?}"
        );
        let (status, _, _) = answer(&door, request("GET", "/read", Some(&own), true)).await;
        assert_eq!(
            status,
            StatusCode::METHOD_NOT_ALLOWED,
            "the own page needs no preflight, and none is answered"
        );
        assert_eq!(runs.load(Ordering::SeqCst), 1);

        let (status, _, body) =
            answer(&door, request("GET", "/read", Some(&another_port), false)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(runs.load(Ordering::SeqCst), 1, "no route ran for it");
    }

    /// The origin of the public base URL a launch declares is the gateway's
    /// own page too: a front serves the page under that URL and hands its
    /// requests on with the listener's own `Host`. Listed or not, such a
    /// request is answered as before, also while access control is off. A
    /// launch that declares no public base URL, or another one, cannot tell
    /// the page from another gateway's.
    #[tokio::test]
    async fn the_origin_of_the_public_base_url_is_the_gateways_own_page() {
        const PUBLIC: &str = "https://ops.example.com";
        let runs = Arc::new(AtomicUsize::new(0));
        let door = answering_listed_origins(
            routes(&runs),
            &ConsoleAllowedOrigins::parse([PUBLIC, LISTED]).expect("two listed origins"),
            None,
        );
        // A request as a listener hands it on: the hosts the listener
        // serves ride on it.
        let served = |origin: &str, public_base_url: Option<&str>| {
            let mut asked = request("GET", "/read", Some(origin), false);
            asked
                .extensions_mut()
                .insert(crate::gateway_composition::ServedHosts::new(
                    "127.0.0.1:8080".parse().expect("a listen address"),
                    public_base_url,
                ));
            asked
        };

        let declared = Some("https://ops.example.com/meta/");
        let (status, headers, body) = answer(&door, served(PUBLIC, declared)).await;
        assert_eq!((status, body.as_str()), (StatusCode::OK, "read"));
        assert!(
            headers
                .iter()
                .all(|(name, _)| !name.starts_with("access-control-")),
            "{headers:?}"
        );
        let (status, _, _) = answer(&door, served(LISTED, declared)).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "another listed origin is another gateway's page"
        );
        for public_base_url in [None, Some("https://elsewhere.example.com")] {
            let (status, _, _) = answer(&door, served(PUBLIC, public_base_url)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{public_base_url:?}");
        }
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }

    /// Switching access control off takes effect at the next request, and
    /// ends a stream a listed origin opened while it was on: the stream
    /// delivers what its route sends, survives a change that leaves access
    /// control on, and ends, with no further frame, when access control is
    /// switched off. The request that opens it again is refused; switching
    /// access control on again answers it again.
    #[tokio::test]
    async fn switching_access_control_off_ends_a_listed_origins_stream() {
        let access = enforcing();
        let (frames, sent) =
            tokio::sync::mpsc::unbounded_channel::<Result<Bytes, std::convert::Infallible>>();
        let sent = Arc::new(std::sync::Mutex::new(Some(sent)));
        let router = Router::new().route(
            "/stream",
            get(move || {
                let sent = sent
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .take();
                async move {
                    let Some(sent) = sent else {
                        return StatusCode::GONE.into_response();
                    };
                    let stream = futures::stream::unfold(sent, |mut sent| async move {
                        sent.recv().await.map(|frame| (frame, sent))
                    });
                    (
                        [(header::CONTENT_TYPE, "text/event-stream")],
                        Body::from_stream(stream),
                    )
                        .into_response()
                }
            }),
        );
        let door = answering_listed_origins(
            router,
            &ConsoleAllowedOrigins::parse([LISTED]).expect("a listed origin"),
            Some(&access),
        );

        let response = door
            .clone()
            .oneshot(request("GET", "/stream", Some(LISTED), false))
            .await
            .expect("the stream opens");
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response
                .headers()
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .and_then(|value| value.to_str().ok()),
            Some(LISTED)
        );
        let mut body = response.into_body().into_data_stream();
        /// The stream's next frame, or `None` at its end. The deadline only
        /// bounds a broken run.
        async fn next(body: &mut BodyDataStream) -> Option<Bytes> {
            tokio::time::timeout(Duration::from_secs(30), body.next())
                .await
                .expect("the stream answers within the deadline")
                .map(|frame| frame.expect("a frame"))
        }

        frames
            .send(Ok(Bytes::from_static(b"data: one\n\n")))
            .expect("the route takes a frame");
        assert_eq!(
            next(&mut body).await,
            Some(Bytes::from_static(b"data: one\n\n"))
        );

        // A change that leaves access control on ends nothing.
        access
            .set_group("ops", crate::access::AccessGroup::default())
            .expect("a group is set");
        frames
            .send(Ok(Bytes::from_static(b"data: two\n\n")))
            .expect("the route takes a frame");
        assert_eq!(
            next(&mut body).await,
            Some(Bytes::from_static(b"data: two\n\n"))
        );

        // Switched off: the stream ends, and a frame its route still sends
        // is not delivered.
        access
            .set_enabled(false)
            .expect("access control is switched off");
        let _ = frames.send(Ok(Bytes::from_static(b"data: three\n\n")));
        assert_eq!(next(&mut body).await, None, "the stream ended");

        // The request that opens it again is refused, and answered again
        // once access control is back on (the row's route has no second
        // stream to give, which its own answer says).
        let (status, _, body) = answer(&door, request("GET", "/stream", Some(LISTED), false)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        access
            .set_enabled(true)
            .expect("access control is switched on");
        let (status, _, _) = answer(&door, request("GET", "/stream", Some(LISTED), false)).await;
        assert_eq!(status, StatusCode::GONE);
    }

    /// The option's parser takes an origin and nothing else: the wildcard,
    /// `null`, a path (a trailing slash is one), credentials, a query, a
    /// fragment, another scheme and white space are each refused, with the
    /// reason named.
    #[test]
    fn the_parser_refuses_everything_but_an_origin() {
        let refused = |value: &str| ConsoleAllowedOrigins::parse([value]).unwrap_err();
        assert_eq!(refused("*"), ConsoleOriginError::Wildcard);
        assert_eq!(
            refused("https://*.example.com"),
            ConsoleOriginError::Wildcard
        );
        assert_eq!(refused("null"), ConsoleOriginError::Null);
        assert_eq!(refused("NULL"), ConsoleOriginError::Null);
        for with_path in [
            "https://console.example.com/",
            "https://console.example.com/console",
            "http://127.0.0.1:8080/",
            "https://console.example.com\\console",
        ] {
            assert_eq!(
                refused(with_path),
                ConsoleOriginError::Path {
                    value: with_path.to_string()
                },
                "{with_path}"
            );
        }
        for with_credentials in [
            "https://person@console.example.com",
            "https://person:secret@console.example.com",
        ] {
            assert_eq!(
                refused(with_credentials),
                ConsoleOriginError::Credentials {
                    value: with_credentials.to_string()
                },
                "{with_credentials}"
            );
        }
        for with_more in [
            "https://console.example.com?mob=a",
            "https://console.example.com#top",
        ] {
            assert_eq!(
                refused(with_more),
                ConsoleOriginError::QueryOrFragment {
                    value: with_more.to_string()
                },
                "{with_more}"
            );
        }
        for no_origin in [
            "",
            "console.example.com",
            "ftp://console.example.com",
            "https://",
            " https://console.example.com",
            "https://console.example.com ",
            "https://console example.com",
            "https://console%2eexample.com",
            "https://console.example.com:port",
        ] {
            assert_eq!(
                refused(no_origin),
                ConsoleOriginError::NotAnOrigin {
                    value: no_origin.to_string()
                },
                "{no_origin:?}"
            );
        }
    }

    /// An origin is kept in the form a browser sends it: scheme and host in
    /// lower case and a default port left out. One named twice is listed
    /// once, and a request's `Origin` is matched as text.
    #[test]
    fn origins_are_kept_serialized_and_matched_as_text() {
        let origins = ConsoleAllowedOrigins::parse([
            "HTTPS://Console.Example.com:443",
            "http://127.0.0.1:8080",
            "https://console.example.com",
            "http://[::1]:9000",
            "http://localhost:80",
        ])
        .unwrap();
        assert_eq!(
            origins.iter().collect::<Vec<_>>(),
            [
                "https://console.example.com",
                "http://127.0.0.1:8080",
                "http://[::1]:9000",
                "http://localhost",
            ]
        );
        assert_eq!(origins.len(), 4);
        assert!(origins.lists("https://console.example.com"));
        assert!(origins.lists("http://127.0.0.1:8080"));
        assert!(!origins.lists("https://console.example.com:443"));
        assert!(!origins.lists("https://console.example.com/"));
        assert!(!origins.lists("https://CONSOLE.example.com"));
        assert!(!origins.lists("http://127.0.0.1:8081"));
        assert!(!origins.lists("null"));
        assert!(!origins.lists("*"));
        assert!(ConsoleAllowedOrigins::none().is_empty());
        assert!(!ConsoleAllowedOrigins::none().lists("https://console.example.com"));
    }

    /// A launch option's value: absent, `null` and an empty list name no
    /// origin; a list of strings is parsed; anything else is refused, and
    /// so are more values than the limit.
    #[test]
    fn the_option_is_a_list_of_at_most_thirty_two_origins() {
        assert!(ConsoleAllowedOrigins::from_json(None).unwrap().is_empty());
        assert!(
            ConsoleAllowedOrigins::from_json(Some(&Value::Null))
                .unwrap()
                .is_empty()
        );
        assert!(
            ConsoleAllowedOrigins::from_json(Some(&json!([])))
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            ConsoleAllowedOrigins::from_json(Some(&json!(["https://console.example.com"])))
                .unwrap()
                .iter()
                .collect::<Vec<_>>(),
            ["https://console.example.com"]
        );
        for not_a_list in [
            json!("https://console.example.com"),
            json!({"origin": "https://console.example.com"}),
            json!(["https://console.example.com", 7]),
            json!(true),
        ] {
            assert_eq!(
                ConsoleAllowedOrigins::from_json(Some(&not_a_list)).unwrap_err(),
                ConsoleOriginError::NotAList,
                "{not_a_list}"
            );
        }
        assert_eq!(
            ConsoleAllowedOrigins::from_json(Some(&json!(["*"]))).unwrap_err(),
            ConsoleOriginError::Wildcard
        );
        let named = |count: usize| {
            (0..count)
                .map(|index| format!("https://console-{index}.example.com"))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ConsoleAllowedOrigins::parse(named(ConsoleAllowedOrigins::MAX))
                .unwrap()
                .len(),
            ConsoleAllowedOrigins::MAX
        );
        assert_eq!(
            ConsoleAllowedOrigins::parse(named(ConsoleAllowedOrigins::MAX + 1)).unwrap_err(),
            ConsoleOriginError::TooMany {
                listed: ConsoleAllowedOrigins::MAX + 1,
                limit: ConsoleAllowedOrigins::MAX,
            }
        );
    }

    /// A request's origin is the gateway's own when its host and its port
    /// are those of the `Host` header. Two gateways on one loopback host
    /// differ by the port alone.
    #[test]
    fn the_own_origin_is_told_by_host_and_port() {
        let own = |origin: &str, host: &str| {
            is_own_origin(origin, Some(&HeaderValue::from_str(host).unwrap()))
        };
        assert!(own("http://127.0.0.1:8080", "127.0.0.1:8080"));
        assert!(!own("http://127.0.0.1:8080", "127.0.0.1:8081"));
        assert!(own("http://localhost:8080", "LOCALHOST:8080"));
        assert!(!own("http://localhost:8080", "127.0.0.1:8080"));
        assert!(own("https://console.example.com", "console.example.com"));
        assert!(own(
            "https://console.example.com",
            "console.example.com:443"
        ));
        assert!(own("http://console.example.com", "console.example.com:80"));
        assert!(!own(
            "https://console.example.com",
            "console.example.com:8443"
        ));
        // A `Host` without a port names the default port of the origin's
        // scheme: an origin on another port is another gateway's.
        assert!(!own(
            "https://console.example.com:8443",
            "console.example.com"
        ));
        assert!(!own(
            "http://console.example.com:8080",
            "console.example.com"
        ));
        assert!(own("http://console.example.com:80", "console.example.com"));
        assert!(!own("https://console.example.com", "other.example.com"));
        // A trailing dot names the same host, on either side.
        assert!(own("https://console.example.com", "console.example.com."));
        assert!(own("https://console.example.com.", "console.example.com"));
        assert!(own("http://[::1]:8080", "[::1]:8080"));
        assert!(!own("http://[::1]:8080", "[::1]:8081"));
        assert!(!own("null", "127.0.0.1:8080"));
        assert!(!is_own_origin("http://127.0.0.1:8080", None));
    }

    const TWO_GATEWAYS: &str = r#"
title = "Ops"

[[gateways]]
id = "west"
name = "West region"
base_url = "https://west.example.com"

[[gateways]]
id = "lab-2"
name = "Lab"
base_url = "HTTP://127.0.0.1:9100"

[agent_list]
group_by = ["role"]
"#;

    /// The `[[gateways]]` tables of a console file are the host's list, in
    /// their order and beside every other table of the file; a file without
    /// one lists none. The experience document carries a list as
    /// `gateways`, and carries no such key for a host that lists none.
    #[test]
    fn a_console_file_lists_the_gateways_the_experience_serves() {
        let listed = ConsoleListedGateways::from_console_config_toml(TWO_GATEWAYS).unwrap();
        assert_eq!(listed.len(), 2);
        let mut experience = json!({ "title": "Ops" });
        listed.attach_to(&mut experience);
        assert_eq!(
            experience,
            json!({
                "title": "Ops",
                "gateways": [
                    { "id": "west", "name": "West region", "base_url": "https://west.example.com" },
                    { "id": "lab-2", "name": "Lab", "base_url": "http://127.0.0.1:9100" },
                ],
            })
        );

        let none = ConsoleListedGateways::from_console_config_toml("title = \"Ops\"\n").unwrap();
        assert!(none.is_empty());
        assert_eq!(none, ConsoleListedGateways::none());
        let mut experience = json!({ "title": "Ops" });
        none.attach_to(&mut experience);
        assert_eq!(experience, json!({ "title": "Ops" }));
    }

    /// A list with a member outside its form, a repeated id, a repeated
    /// base URL, an unknown member, more gateways than the limit, or the
    /// serving gateway's own origin is refused.
    #[test]
    fn a_list_outside_its_form_is_refused() {
        let table = |id: &str, name: &str, base_url: &str| {
            format!("[[gateways]]\nid = \"{id}\"\nname = \"{name}\"\nbase_url = \"{base_url}\"\n")
        };
        let refused =
            |text: &str| ConsoleListedGateways::from_console_config_toml(text).unwrap_err();
        let good_url = "https://west.example.com";
        for id in ["", "-west", "West", "west_1", "west.1", &"a".repeat(33)] {
            assert_eq!(
                refused(&table(id, "West", good_url)),
                ConsoleListedGatewaysError::Id { id: id.to_string() },
                "{id:?}"
            );
        }
        ConsoleListedGateways::from_console_config_toml(&table(&"a".repeat(32), "West", good_url))
            .unwrap();
        ConsoleListedGateways::from_console_config_toml(&table("9-west", "West", good_url))
            .unwrap();
        for name in [String::new(), "n".repeat(81)] {
            assert_eq!(
                refused(&table("west", &name, good_url)),
                ConsoleListedGatewaysError::Name {
                    id: "west".to_string()
                }
            );
        }
        ConsoleListedGateways::from_console_config_toml(&table("west", &"n".repeat(80), good_url))
            .unwrap();
        assert_eq!(
            refused(&table("west", "West", "https://west.example.com/console")),
            ConsoleListedGatewaysError::BaseUrl {
                id: "west".to_string(),
                error: ConsoleOriginError::Path {
                    value: "https://west.example.com/console".to_string()
                },
            }
        );
        assert_eq!(
            refused(&table("west", "West", "*")),
            ConsoleListedGatewaysError::BaseUrl {
                id: "west".to_string(),
                error: ConsoleOriginError::Wildcard,
            }
        );
        assert_eq!(
            refused(&format!(
                "{}{}",
                table("west", "West", good_url),
                table("west", "West again", "https://west-2.example.com")
            )),
            ConsoleListedGatewaysError::RepeatedId {
                id: "west".to_string()
            }
        );
        // A base URL is repeated when its serialized form is: the second
        // entry names the first one's gateway again.
        assert_eq!(
            refused(&format!(
                "{}{}",
                table("west", "West", good_url),
                table("west-2", "West again", "HTTPS://West.Example.com:443")
            )),
            ConsoleListedGatewaysError::RepeatedBaseUrl {
                id: "west-2".to_string(),
                base_url: good_url.to_string(),
            }
        );
        assert!(matches!(
            refused("[[gateways]]\nid = \"west\"\nname = \"West\"\n"),
            ConsoleListedGatewaysError::Toml(_)
        ));
        assert!(matches!(
            refused(&format!(
                "{}token = \"t\"\n",
                table("west", "West", good_url)
            )),
            ConsoleListedGatewaysError::Toml(_)
        ));
        assert!(matches!(
            refused("gateways = \"https://west.example.com\"\n"),
            ConsoleListedGatewaysError::Toml(_)
        ));
        let many = |count: usize| {
            (0..count)
                .map(|index| {
                    table(
                        &format!("g{index}"),
                        "Gateway",
                        &format!("https://g{index}.example.com"),
                    )
                })
                .collect::<String>()
        };
        assert_eq!(
            ConsoleListedGateways::from_console_config_toml(&many(ConsoleListedGateways::MAX))
                .unwrap()
                .len(),
            ConsoleListedGateways::MAX
        );
        assert_eq!(
            refused(&many(ConsoleListedGateways::MAX + 1)),
            ConsoleListedGatewaysError::TooMany {
                listed: ConsoleListedGateways::MAX + 1,
                limit: ConsoleListedGateways::MAX,
            }
        );
    }

    /// The list names other gateways: the serving gateway's own origin (a
    /// loopback name with its port, the address it is bound to, or its
    /// public base URL's origin) is refused, and another port of the same
    /// host is another gateway.
    #[test]
    fn a_list_that_names_its_own_gateway_is_refused() {
        let listing = |base_url: &str| {
            ConsoleListedGateways::new([ListedGateway::new("other", "Other", base_url).unwrap()])
                .unwrap()
        };
        let loopback: SocketAddr = "127.0.0.1:8080".parse().unwrap();
        let public = Some("https://console.example.com/meta/");
        for own in [
            "http://127.0.0.1:8080",
            "http://localhost:8080",
            "http://[::1]:8080",
            "https://console.example.com",
        ] {
            assert_eq!(
                listing(own)
                    .refusing_own_origin(loopback, public)
                    .unwrap_err(),
                ConsoleListedGatewaysError::OwnOrigin {
                    id: "other".to_string(),
                    base_url: own.to_string(),
                },
                "{own}"
            );
        }
        for other in [
            "http://127.0.0.1:8081",
            "http://localhost:9100",
            "https://west.example.com",
            "http://console.example.com",
        ] {
            assert_eq!(
                listing(other)
                    .refusing_own_origin(loopback, public)
                    .unwrap()
                    .len(),
                1,
                "{other}"
            );
        }
        let bound: SocketAddr = "192.168.0.10:8080".parse().unwrap();
        assert!(matches!(
            listing("http://192.168.0.10:8080").refusing_own_origin(bound, None),
            Err(ConsoleListedGatewaysError::OwnOrigin { .. })
        ));
        let every_interface: SocketAddr = "0.0.0.0:8080".parse().unwrap();
        assert_eq!(
            listing("http://192.168.0.10:8080")
                .refusing_own_origin(every_interface, None)
                .unwrap()
                .len(),
            1,
            "a listener bound to every interface names no address of its own"
        );
        assert!(
            ConsoleListedGateways::none()
                .refusing_own_origin(loopback, public)
                .unwrap()
                .is_empty()
        );
    }
}
