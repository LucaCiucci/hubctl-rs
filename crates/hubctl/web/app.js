"use strict";

const refreshButton = document.querySelector("#refresh");
const refreshInterval = document.querySelector("#refresh-interval");
const copyButton = document.querySelector("#copy-mermaid");
const action = document.querySelector("#action");
const stats = document.querySelector("#stats");
const hint = document.querySelector("#hint");
const message = document.querySelector("#message");
const topology = document.querySelector("#topology");
const controls = new Map();
const actionLabels = {
  toggle: "toggle power",
  cycle: "cycle power",
  on: "turn power on",
  off: "turn power off",
};
let busy = false;
let refreshTimer;
let lastSnapshot;

async function request(url, options) {
  const response = await fetch(url, options);
  if (!response.ok) {
    const body = await response.text();
    let detail;
    try { detail = JSON.parse(body).error; } catch { detail = body; }
    throw new Error(detail || `HTTP ${response.status}`);
  }
  return response;
}

function showMessage(text) {
  message.textContent = text;
}

function setBusy(value) {
  busy = value;
  refreshButton.disabled = value;
  topology.setAttribute("aria-busy", String(value));
  scheduleRefresh();
}

function scheduleRefresh() {
  clearTimeout(refreshTimer);
  if (!busy && !document.hidden) {
    refreshTimer = setTimeout(refreshIfVisible, Number(refreshInterval.value) * 1000);
  }
}

function updateActionLabels() {
  const label = actionLabels[action.value];
  hint.textContent = `Double-click a port to ${label}.`;
  topology.querySelectorAll("[data-controllable]").forEach(node => {
    const { location, port } = controls.get(node.dataset.id);
    node.setAttribute("aria-label", `Hub ${location}, port ${port}: ${label}`);
  });
}

function clearDiagram() {
  lastSnapshot = null;
  copyButton.disabled = true;
  controls.clear();
  topology.replaceChildren();
  stats.textContent = "—";
}

function render(snapshot) {
  const focusedPort = document.activeElement?.dataset.id;
  clearDiagram();
  const numHubs = snapshot.hubs.length;
  const numPorts = snapshot.hubs.reduce((count, hub) => count + hub.ports.length, 0);
  const plural = (count, noun) => `${count} ${noun}${count === 1 ? "" : "s"}`;
  stats.textContent = `${plural(numHubs, "hub")} · ${plural(numPorts, "port")}`;
  if (snapshot.diagram_error) return `Diagram unavailable: ${snapshot.diagram_error}`;
  if (!snapshot.diagram) return "No compatible USB hubs found.";

  for (const hub of snapshot.hubs) {
    for (const port of hub.ports) {
      if (port.power !== null && port.port <= 14) {
        controls.set(port.node_id, { location: hub.location, port: port.port });
      }
    }
  }

  const svg = new DOMParser().parseFromString(snapshot.diagram, "image/svg+xml").documentElement;
  if (svg.localName !== "svg" || svg.namespaceURI !== "http://www.w3.org/2000/svg") {
    return "Diagram unavailable.";
  }
  topology.append(document.importNode(svg, true));
  topology.querySelectorAll("g.node[data-id]").forEach(node => {
    if (!controls.has(node.dataset.id)) return;
    node.setAttribute("data-controllable", "");
    node.setAttribute("tabindex", "0");
    node.setAttribute("role", "button");
    if (node.dataset.id === focusedPort) node.focus({ preventScroll: true });
  });
  updateActionLabels();
  return "";
}

async function refresh() {
  const response = await request("/api/hubs");
  const source = await response.text();
  if (source === lastSnapshot?.source) return lastSnapshot.note;

  const snapshot = JSON.parse(source);
  const note = render(snapshot);
  lastSnapshot = { source, note, mermaid: snapshot.mermaid };
  copyButton.disabled = !snapshot.mermaid;
  return note;
}

async function refreshPage(announce) {
  if (busy) return;
  setBusy(true);
  if (announce) showMessage("Reading USB hubs…");
  try {
    showMessage(await refresh());
  } catch (error) {
    clearDiagram();
    showMessage(error.message);
  } finally {
    setBusy(false);
  }
}

function refreshIfVisible() {
  if (!document.hidden) refreshPage(false);
}

async function copyMermaid() {
  const source = lastSnapshot?.mermaid;
  if (!source) return;
  try {
    await navigator.clipboard.writeText(source);
    showMessage("Mermaid copied.");
  } catch {
    showMessage("Could not copy Mermaid. Check your browser's clipboard permissions.");
  }
}

async function changePower({ location, port }) {
  if (busy) return;
  const selected = action.value;
  const label = action.options[action.selectedIndex].textContent;
  setBusy(true);
  showMessage(`${label}: hub ${location}, port ${port}…`);
  let commandError;
  try {
    await request(`/api/hubs/${encodeURIComponent(location)}/ports/${port}/actions`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ action: selected }),
    });
  } catch (error) {
    commandError = error.message;
  }
  try {
    const note = document.hidden ? "" : await refresh();
    showMessage(commandError || note);
  } catch (error) {
    clearDiagram();
    showMessage(`${commandError || "Power command sent."} Refresh failed: ${error.message}`);
  } finally {
    setBusy(false);
  }
}

function activatePort(event) {
  const node = event.target.closest("[data-controllable]");
  const control = node && controls.get(node.dataset.id);
  if (control) changePower(control);
}

refreshButton.addEventListener("click", () => refreshPage(true));
refreshInterval.addEventListener("change", scheduleRefresh);
copyButton.addEventListener("click", copyMermaid);
document.addEventListener("visibilitychange", () => {
  clearTimeout(refreshTimer);
  refreshIfVisible();
});
action.addEventListener("change", updateActionLabels);
topology.addEventListener("dblclick", activatePort);
topology.addEventListener("keydown", event => {
  if (event.repeat || (event.key !== "Enter" && event.key !== " ")) return;
  if (!event.target.closest("[data-controllable]")) return;
  event.preventDefault();
  activatePort(event);
});
refreshIfVisible();
