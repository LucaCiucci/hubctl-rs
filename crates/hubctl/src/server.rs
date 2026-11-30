use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use merman::{OperationControl, RenderOutput, RenderRequest, Renderer, SvgRequest};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use uhubctl::{HubWithPorts, PortPower};

use crate::{Action, DEFAULT_CYCLE_DELAY_MS, apply_power};

static PAGE: &str = include_str!("../web/index.html");
static CSS: &str = include_str!("../web/style.css");
static JAVASCRIPT: &str = include_str!("../web/app.js");

type UsbLock = Arc<Mutex<()>>;
type ApiError = (StatusCode, Json<ErrorBody>);

pub async fn run(listen: SocketAddr) -> anyhow::Result<()> {
    let listener = tokio::net::TcpListener::bind(listen)
        .await
        .with_context(|| format!("could not listen on {listen}"))?;
    let address = listener.local_addr()?;
    let router = Router::new()
        .route("/", get(|| async { Html(PAGE) }))
        .route(
            "/style.css",
            get(|| async { ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], CSS) }),
        )
        .route(
            "/app.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    JAVASCRIPT,
                )
            }),
        )
        .route("/api/hubs", get(list_hubs))
        .route("/api/hubs/{location}/ports/{port}/power", put(set_power))
        .route(
            "/api/hubs/{location}/ports/{port}/actions",
            post(run_action),
        )
        .with_state(UsbLock::default())
        .layer(middleware::from_fn_with_state(address, local_request));

    eprintln!("USB power control listening on http://{address}");
    axum::serve(listener, router)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

async fn local_request(
    State(address): State<SocketAddr>,
    request: Request,
    next: Next,
) -> Response {
    let host = request
        .headers()
        .get(header::HOST)
        .and_then(|value| value.to_str().ok());
    let Some(host) = host.filter(|host| allowed_host(host, address)) else {
        return api_error(StatusCode::FORBIDDEN, "invalid Host").into_response();
    };
    if let Some(origin) = request.headers().get(header::ORIGIN)
        && origin.to_str().ok() != Some(format!("http://{host}").as_str())
    {
        return api_error(StatusCode::FORBIDDEN, "invalid Origin").into_response();
    }
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(
        "default-src 'self'; style-src 'self' 'unsafe-inline'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'",
    ));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn allowed_host(host: &str, address: SocketAddr) -> bool {
    let authority = address.to_string();
    host == authority
        || host.eq_ignore_ascii_case(&format!("localhost:{}", address.port()))
        || (address.port() == 80
            && (host.eq_ignore_ascii_case("localhost")
                || authority.strip_suffix(":80") == Some(host)))
}

#[derive(Serialize)]
struct Snapshot {
    hubs: Vec<HubView>,
    mermaid: Option<String>,
    diagram: Option<String>,
    diagram_error: Option<String>,
}

#[derive(Serialize)]
struct HubView {
    location: String,
    description: String,
    parent: Option<ParentView>,
    ports: Vec<PortView>,
}

#[derive(Serialize)]
struct ParentView {
    location: String,
    port: u8,
}

#[derive(Serialize)]
struct PortView {
    node_id: String,
    port: u8,
    power: Option<Power>,
    connected: Option<bool>,
    device_description: Option<String>,
    error: Option<String>,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Power {
    On,
    Off,
}

impl From<Power> for Action {
    fn from(power: Power) -> Self {
        match power {
            Power::On => Self::On,
            Power::Off => Self::Off,
        }
    }
}

impl From<PortPower> for Power {
    fn from(power: PortPower) -> Self {
        match power {
            PortPower::On => Self::On,
            PortPower::Off => Self::Off,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PowerRequest {
    power: Power,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ActionRequest {
    action: Action,
}

#[derive(Serialize)]
struct ErrorBody {
    error: String,
}

async fn list_hubs(State(usb): State<UsbLock>) -> Result<Json<Snapshot>, ApiError> {
    let guard = usb.lock_owned().await;
    let snapshot = tokio::task::spawn_blocking(move || {
        let hubs = uhubctl::list_hubs_with_ports()?;
        drop(guard);

        let (mermaid, diagram, diagram_error) = if hubs.is_empty() {
            (None, None, None)
        } else {
            match mermaid_source(&hubs) {
                Ok(source) => match render_diagram(&source) {
                    Ok(diagram) => (Some(source), Some(diagram), None),
                    Err(error) => (Some(source), None, Some(error.to_string())),
                },
                Err(error) => (None, None, Some(error.to_string())),
            }
        };
        Ok(Snapshot {
            hubs: hubs.into_iter().map(hub_view).collect(),
            mermaid,
            diagram,
            diagram_error,
        })
    })
    .await
    .map_err(worker_error)?
    .map_err(usb_error)?;
    Ok(Json(snapshot))
}

fn hub_view(snapshot: HubWithPorts) -> HubView {
    let hub = snapshot.hub;
    let ports = (1..=hub.port_count)
        .zip(snapshot.ports)
        .map(|(port, info)| {
            let mut view = PortView {
                node_id: crate::diagram::port_node_id(&hub.location, port),
                port,
                power: None,
                connected: None,
                device_description: None,
                error: None,
            };
            match info {
                Ok(info) => {
                    view.power = Some(info.status.power.into());
                    view.connected = Some(info.status.connected);
                    view.device_description = info.device_description;
                }
                Err(error) => view.error = Some(error.to_string()),
            }
            view
        })
        .collect();
    HubView {
        location: hub.location,
        description: hub.description,
        parent: hub.parent.map(|parent| ParentView {
            location: parent.location,
            port: parent.port,
        }),
        ports,
    }
}

fn mermaid_source(hubs: &[HubWithPorts]) -> anyhow::Result<String> {
    let mut source = Vec::new();
    crate::diagram::write_diagram(&mut source, hubs)?;
    Ok(String::from_utf8(source)?)
}

fn render_diagram(mermaid: &str) -> anyhow::Result<String> {
    let mut source = String::from(
        "---\nconfig:\n  htmlLabels: false\n  layout: elk\n  elk:\n    considerModelOrder: NODES_AND_EDGES\n    forceNodeModelOrder: true\n---\n",
    );
    source.push_str(mermaid);
    let output = Renderer::new().render(RenderRequest::svg(
        &source,
        OperationControl::new(),
        SvgRequest::default(),
    ))?;
    let RenderOutput::Svg(Some(svg)) = output else {
        anyhow::bail!("Merman produced no SVG");
    };
    Ok(svg.svg().to_owned())
}

async fn set_power(
    State(usb): State<UsbLock>,
    Path((location, port)): Path<(String, u8)>,
    Json(request): Json<PowerRequest>,
) -> Result<StatusCode, ApiError> {
    run_power_action(usb, location, port, request.power.into()).await
}

async fn run_action(
    State(usb): State<UsbLock>,
    Path((location, port)): Path<(String, u8)>,
    Json(request): Json<ActionRequest>,
) -> Result<StatusCode, ApiError> {
    run_power_action(usb, location, port, request.action).await
}

async fn run_power_action(
    usb: UsbLock,
    location: String,
    port: u8,
    action: Action,
) -> Result<StatusCode, ApiError> {
    let guard = usb.lock_owned().await;
    tokio::task::spawn_blocking(move || {
        let _guard = guard;
        apply_power(
            action,
            &location,
            port,
            Duration::from_millis(DEFAULT_CYCLE_DELAY_MS.into()),
        )
    })
    .await
    .map_err(worker_error)?
    .map_err(usb_error)?;
    Ok(StatusCode::NO_CONTENT)
}

fn usb_error(error: uhubctl::Error) -> ApiError {
    let status = match error {
        uhubctl::Error::InvalidLocation(_) | uhubctl::Error::Libusb(-2) => StatusCode::BAD_REQUEST,
        uhubctl::Error::Libusb(-3) => StatusCode::FORBIDDEN,
        uhubctl::Error::Libusb(-4 | -5) => StatusCode::NOT_FOUND,
        uhubctl::Error::Libusb(-12) => StatusCode::UNPROCESSABLE_ENTITY,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    };
    api_error(status, error.to_string())
}

fn worker_error(error: tokio::task::JoinError) -> ApiError {
    eprintln!("USB worker failed: {error}");
    api_error(StatusCode::INTERNAL_SERVER_ERROR, "USB worker failed")
}

fn api_error(status: StatusCode, error: impl Into<String>) -> ApiError {
    (
        status,
        Json(ErrorBody {
            error: error.into(),
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use uhubctl::{HubInfo, PortInfo, PortStatus};

    #[test]
    fn render_preserves_the_port_id_for_browser_controls() {
        let hubs = [HubWithPorts {
            hub: HubInfo {
                location: "3-2.4".into(),
                description: "Test hub".into(),
                port_count: 1,
                parent: None,
            },
            ports: vec![Ok(PortInfo {
                status: PortStatus {
                    power: PortPower::On,
                    connected: false,
                },
                device_description: None,
            })],
        }];
        let source = mermaid_source(&hubs).unwrap();
        assert!(source.starts_with("flowchart TD\n"));
        assert!(source.contains("hub_3_2_4_p1"));
        let svg = render_diagram(&source).unwrap();
        assert!(svg.contains(r#"data-id="hub_3_2_4_p1""#));
        assert!(!svg.contains("<foreignObject"));
    }

    #[test]
    fn render_uses_rounded_elbows_and_preserves_port_order() {
        let svg = render_diagram(
            "flowchart TD\n    hub --> p1 & p2 & p3 & p4\n    p2 --> child\n    child --> c1 & c2\n    c1 --> accessory\n    p3 --> device\n",
        )
        .unwrap();

        let positions: [(f64, f64); 4] = ["p1", "p2", "p3", "p4"].map(|port| {
            let id = format!("data-id=\"{port}\"");
            let node = svg
                .split('<')
                .find(|tag| tag.contains("data-et=\"node\"") && tag.contains(&id))
                .unwrap();
            let position = node.split_once("transform=\"translate(").unwrap().1;
            let (x, y) = position.split_once(')').unwrap().0.split_once(',').unwrap();
            (x.parse().unwrap(), y.parse().unwrap())
        });
        assert!(positions.windows(2).all(|pair| pair[0].0 < pair[1].0));
        assert!(positions.iter().all(|(_, y)| *y == positions[0].1));
        assert!(svg.split('<').any(|tag| {
            tag.contains("data-edge=\"true\"")
                && tag
                    .split_once(" d=\"")
                    .is_some_and(|(_, path)| path.split('\"').next().unwrap().contains('Q'))
        }));
    }

    #[test]
    fn rejects_unrelated_hosts() {
        let address = "127.0.0.1:8787".parse().unwrap();
        assert!(allowed_host("localhost:8787", address));
        assert!(allowed_host("127.0.0.1:8787", address));
        assert!(!allowed_host("localhost.attacker.example:8787", address));
        assert!(!allowed_host("127.0.0.1:4321", address));
    }
}
