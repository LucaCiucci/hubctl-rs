//! Mermaid output for USB topology snapshots.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::io::{self, Write};

use uhubctl::{HubWithPorts, PortPower, PortStatus};

const DIAGRAM_STYLE: &str = r#"flowchart TD
    classDef hub,device fill-opacity:0.55;
    classDef onConnected fill:#dcfce7,fill-opacity:0.55,stroke:#166534,stroke-width:3px,color:#17251b;
    classDef onEmpty fill:#dcfce7,fill-opacity:0.30,stroke:#166534,stroke-dasharray:4 3,color:#17251b;
    classDef offConnected fill:#e2e8f0,fill-opacity:0.55,stroke:#475569,stroke-width:3px,color:#172033;
    classDef offEmpty fill:#e2e8f0,fill-opacity:0.30,stroke:#475569,stroke-dasharray:4 3,color:#172033;
    classDef unknown fill:#fef3c7,fill-opacity:0.55,stroke:#92400e,stroke-dasharray:4 3,color:#422006;
"#;

enum Node<'a> {
    Hub(&'a str, Option<&'a str>),
    Port(&'a str, u8, Option<PortStatus>),
    Device(&'a str, u8, &'a str),
}

impl Node<'_> {
    fn topology_order(&self) -> (Vec<u16>, bool) {
        let (location, port) = match *self {
            Self::Hub(location, _) => (location, None),
            Self::Port(location, port, _) | Self::Device(location, port, _) => {
                (location, Some(port))
            }
        };
        // At a given path, declare the port before its child hub or device.
        (usb_path(location, port), !matches!(self, Self::Port(..)))
    }

    fn write(&self, out: &mut impl Write) -> io::Result<()> {
        match *self {
            Self::Hub(location, Some(description)) => {
                let id = hub_id(location);
                let label = escape_label(&format!("{location} — {description}"));
                writeln!(out, "    {id}[[{label:?}]]:::hub")
            }
            Self::Hub(location, None) => {
                let id = hub_id(location);
                let label = escape_label(location);
                writeln!(out, "    {id}[\"Hub {label}\"]:::hub")
            }
            Self::Port(location, port, status) => write_port(out, &hub_id(location), port, status),
            Self::Device(location, port, description) => {
                let id = port_node_id(location, port);
                let label = escape_label(description);
                writeln!(out, "    {id} --> {id}_device[\"{label}\"]:::device")
            }
        }
    }
}

fn usb_path(location: &str, port: Option<u8>) -> Vec<u16> {
    location
        .split(['-', '.'])
        .map(|part| part.parse::<u16>().unwrap_or(u16::MAX))
        .chain(port.map(u16::from))
        .collect()
}

/// Write a Mermaid flowchart for a USB snapshot.
pub fn write_diagram(mut out: impl Write, hubs: &[HubWithPorts]) -> io::Result<()> {
    let mut nodes = Vec::new();
    let mut known_hubs = BTreeSet::new();
    let mut known_ports = BTreeSet::new();
    let mut links: Vec<_> = hubs
        .iter()
        .filter_map(|snapshot| {
            let parent = snapshot.hub.parent.as_ref()?;
            Some((
                parent.location.as_str(),
                parent.port,
                snapshot.hub.location.as_str(),
            ))
        })
        .collect();
    let upstream_ports: BTreeSet<_> = links
        .iter()
        .map(|&(location, port, _)| (location, port))
        .collect();
    for HubWithPorts { hub, ports } in hubs {
        let loc = hub.location.as_str();
        nodes.push(Node::Hub(loc, Some(&hub.description)));
        known_hubs.insert(loc);
        for (port, info) in (1..=hub.port_count).zip(ports) {
            let info = info.as_ref().ok();
            nodes.push(Node::Port(loc, port, info.map(|info| info.status)));
            if !upstream_ports.contains(&(loc, port))
                && let Some(description) = info.and_then(|info| info.device_description.as_deref())
            {
                nodes.push(Node::Device(loc, port, description));
            }
            known_ports.insert((loc, port));
        }
    }

    for &(location, port) in &upstream_ports {
        if known_hubs.insert(location) {
            nodes.push(Node::Hub(location, None));
        }
        if known_ports.insert((location, port)) {
            nodes.push(Node::Port(location, port, None));
        }
    }

    // ELK uses the first declaration of each node to establish model order.
    nodes.sort_by_cached_key(Node::topology_order);
    links.sort_by_cached_key(|&(location, port, _)| usb_path(location, Some(port)));
    writeln!(out, "{DIAGRAM_STYLE}")?;
    for node in nodes {
        node.write(&mut out)?;
    }

    writeln!(out, "\n    %% Upstream links")?;
    for (location, port, child) in links {
        writeln!(
            out,
            "    {} --> {}",
            port_node_id(location, port),
            hub_id(child)
        )?;
    }
    Ok(())
}

fn write_port(
    out: &mut impl Write,
    hub: &str,
    port: u8,
    status: Option<PortStatus>,
) -> io::Result<()> {
    let (label, class) = match status.map(|s| (s.power, s.connected)) {
        Some((PortPower::On, true)) => ("On · Connected", "onConnected"),
        Some((PortPower::On, false)) => ("On · Empty", "onEmpty"),
        Some((PortPower::Off, true)) => ("Off · Connected", "offConnected"),
        Some((PortPower::Off, false)) => ("Off · Empty", "offEmpty"),
        None => ("Status unavailable", "unknown"),
    };
    let id = format!("{hub}_p{port}");
    writeln!(out, "    {hub} --> {id}(\"Port {port} · {label}\")")?;
    writeln!(out, "    class {id} {class};")
}

fn hub_id(location: &str) -> String {
    // Locations consist of decimal numbers separated by hyphens and dots.
    format!("hub_{}", location.replace(['-', '.'], "_"))
}

/// The Mermaid node identifier for a port at a USB location.
pub fn port_node_id(location: &str, port: u8) -> String {
    format!("{}_p{port}", hub_id(location))
}

fn escape_label(label: &str) -> String {
    let mut escaped = String::new();
    for ch in label.chars() {
        match ch {
            '"' | '#' | '&' | '<' | '>' | '[' | ']' | '`' | '%' | '\\' | ';' => {
                write!(escaped, "#{};", u32::from(ch)).unwrap();
            }
            ch if ch.is_control() => escaped.push(' '),
            ch => escaped.push(ch),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;
    use uhubctl::{Error, HubInfo, ParentPort, PortInfo};

    #[test]
    fn renders_port_states_and_upstream_links() {
        let hubs = [
            HubInfo {
                location: "3-2.4".into(),
                description: "Child".into(),
                port_count: 1,
                parent: Some(ParentPort {
                    location: "3-2".into(),
                    port: 4,
                }),
            },
            HubInfo {
                location: "3-2".into(),
                description: "Test \"hub\" [USB]\nOther".into(),
                port_count: 4,
                parent: Some(ParentPort {
                    location: "3".into(),
                    port: 2,
                }),
            },
        ];
        let mut hubs = hubs.map(|hub| {
            let ports = (1..=hub.port_count)
                .map(|port| {
                    if hub.location != "3-2" {
                        return Err(Error::Libusb(-1));
                    }
                    Ok(PortInfo {
                        status: PortStatus {
                            power: if port <= 2 {
                                PortPower::On
                            } else {
                                PortPower::Off
                            },
                            connected: port % 2 == 0,
                        },
                        device_description: match port {
                            2 => Some("0483:572a WeAct \"HID Bootloader\"".into()),
                            4 => Some("Duplicate downstream hub".into()),
                            _ => None,
                        },
                    })
                })
                .collect();
            HubWithPorts { hub, ports }
        });
        let mut output = Vec::new();
        write_diagram(&mut output, &hubs).unwrap();
        hubs.reverse();
        let mut reversed = Vec::new();
        write_diagram(&mut reversed, &hubs).unwrap();
        assert_eq!(output, reversed);
        let output = String::from_utf8(output).unwrap();
        assert!(output.contains("Test #34;hub#34; #91;USB#93; Other"));
        assert!(output.contains("hub_3_p2 --> hub_3_2"));
        assert!(output.contains("hub_3_2_p4 --> hub_3_2_4"));
        assert!(output.contains(
            "hub_3_2_p2 --> hub_3_2_p2_device[\"0483:572a WeAct #34;HID Bootloader#34;\"]"
        ));
        let device = output.find("hub_3_2_p2_device[").unwrap();
        let downstream_hub = output.find("hub_3_2_4[[").unwrap();
        assert!(device < downstream_hub);
        assert!(!output.contains("hub_3_2_p4_device"));
        for (node, class) in [
            ("hub_3_2_p1", "onEmpty"),
            ("hub_3_2_p2", "onConnected"),
            ("hub_3_2_p3", "offEmpty"),
            ("hub_3_2_p4", "offConnected"),
            ("hub_3_2_4_p1", "unknown"),
            ("hub_3_p2", "unknown"),
        ] {
            assert!(output.contains(&format!("class {node} {class};")));
        }
    }
}
