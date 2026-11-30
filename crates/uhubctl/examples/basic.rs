use uhubctl::list_hubs;

fn main() -> anyhow::Result<()> {
    let hubs = list_hubs().unwrap();
    for hub in hubs {
        println!("Hub:");
        println!("  location: {}", hub.location);
        println!("  description: {:?}", hub.description);
        println!("  port count: {}", hub.port_count);
        println!("  parent: {:?}", hub.parent);
    }
    Ok(())
}
