#[cfg(feature = "server")]
mod server;
#[cfg(feature = "server")]
mod diagram;

use std::collections::BTreeSet;
#[cfg(feature = "server")]
use std::net::SocketAddr;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand, ValueEnum};
use serde::Deserialize;
use uhubctl::PortPower;

const DEFAULT_CYCLE_DELAY_MS: u32 = 2000;

#[derive(Parser)]
#[command(version, about)]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show compatible hubs, port power, and attached devices.
    Status {
        #[arg(short, long)]
        location: Option<String>,
    },
    /// Change power on specific ports of one hub.
    Power {
        action: Action,
        #[arg(short, long)]
        location: String,
        /// Ports or ranges, such as 1,3-5.
        #[arg(short, long = "ports", value_parser = parse_ports)]
        ports: PortSelection,
        /// Time to leave each port off when cycling.
        #[arg(long, default_value_t = DEFAULT_CYCLE_DELAY_MS, value_parser = clap::value_parser!(u32).range(0..=i32::MAX.into()))]
        delay_ms: u32,
    },
    /// Serve the control panel and HTTP API on a loopback address.
    #[cfg(feature = "server")]
    Server {
        #[arg(long, default_value = "127.0.0.1:8787")]
        listen: SocketAddr,
    },
}

#[derive(Clone, Copy, Deserialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
enum Action {
    On,
    Off,
    Toggle,
    Cycle,
}

#[derive(Clone)]
struct PortSelection(BTreeSet<u8>);

fn parse_ports(value: &str) -> Result<PortSelection, String> {
    let mut ports = BTreeSet::new();
    for range in value.split(',') {
        let (first, last) = range.split_once('-').unwrap_or((range, range));
        let (Ok(first), Ok(last)) = (first.parse::<u8>(), last.parse::<u8>()) else {
            return Err(format!("invalid port or range: {range}"));
        };
        if first == 0 || first > last || last > 14 {
            return Err(format!(
                "expected an ascending port range within 1–14: {range}"
            ));
        }
        ports.extend(first..=last);
    }
    Ok(PortSelection(ports))
}

fn main() -> Result<()> {
    match Args::parse().command {
        Command::Status { location } => show_status(location.as_deref()),
        Command::Power {
            action,
            location,
            ports,
            delay_ms,
        } => change_power(
            action,
            &location,
            ports,
            Duration::from_millis(delay_ms.into()),
        ),
        #[cfg(feature = "server")]
        Command::Server { listen } => {
            ensure!(
                listen.ip().is_loopback(),
                "--listen must use a loopback address"
            );
            tokio::runtime::Runtime::new()?.block_on(server::run(listen))
        }
    }
}

fn show_status(location: Option<&str>) -> Result<()> {
    let hubs = uhubctl::list_hubs_with_ports()?;
    let mut found = false;
    for snapshot in hubs {
        if location.is_some_and(|location| snapshot.hub.location != location) {
            continue;
        }
        found = true;
        println!(
            "Hub {} [{}]",
            snapshot.hub.location, snapshot.hub.description
        );
        for (port, info) in (1..=snapshot.hub.port_count).zip(snapshot.ports) {
            match info {
                Ok(info) => {
                    let power = if info.status.power == PortPower::On {
                        "on"
                    } else {
                        "off"
                    };
                    let connection = if info.status.connected {
                        "connected"
                    } else {
                        "empty"
                    };
                    let device = info
                        .device_description
                        .map(|description| format!(" [{description}]"))
                        .unwrap_or_default();
                    println!("  Port {port}: {power}, {connection}{device}");
                }
                Err(error) => println!("  Port {port}: {error}"),
            }
        }
    }
    if let Some(location) = location {
        ensure!(found, "no compatible hub at {location}");
    } else if !found {
        println!("No compatible hubs found.");
    }
    Ok(())
}

fn change_power(
    action: Action,
    location: &str,
    ports: PortSelection,
    delay: Duration,
) -> Result<()> {
    let hub = uhubctl::list_hubs()?
        .into_iter()
        .find(|hub| hub.location == location)
        .with_context(|| format!("no compatible hub at {location}"))?;
    ensure!(
        ports.0.last().is_some_and(|port| *port <= hub.port_count),
        "hub {location} has {} ports",
        hub.port_count
    );

    for port in ports.0 {
        apply_power(action, location, port, delay)
            .with_context(|| format!("hub {location}, port {port}"))?;
    }
    Ok(())
}

fn apply_power(
    action: Action,
    location: &str,
    port: u8,
    delay: Duration,
) -> Result<(), uhubctl::Error> {
    match action {
        Action::On => uhubctl::set_port_power(location, port, PortPower::On),
        Action::Off => uhubctl::set_port_power(location, port, PortPower::Off),
        Action::Cycle => uhubctl::cycle_port_power(location, port, delay),
        Action::Toggle => {
            let power = match uhubctl::get_port_power(location, port)? {
                PortPower::On => PortPower::Off,
                PortPower::Off => PortPower::On,
            };
            uhubctl::set_port_power(location, port, power)
        }
    }
}
