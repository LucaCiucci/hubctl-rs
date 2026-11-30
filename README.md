# hubctl-rs
Rust bindings and custom interface for uhubctl

This repository contains Rust bindings for [`uhubctl`](https://github.com/mvp/uhubctl) and a custom interface for controlling USB hub port power.

- [`uhubctl-sys`](./crates/uhubctl-sys): raw bindings
- [`uhubctl`](./crates/uhubctl): Safe Rust bindings
- [`hubctl`](./crates/hubctl): Command line and browser interface for controlling USB hub port power

## Web UI

The web UI allows you to control USB hub port power through a browser interface. You can toggle, cycle, turn on, or turn off ports directly from the diagram.

![Web UI](img/image.png)

## Setup

Make sure you have the necessary permissions and that your user is part of the
`dialout` group, otherwise you will need to use `sudo` to use the (u)hubctl
commands:
```bash
cat crates/uhubctl-sys/uhubctl/udev/rules.d/52-usb.rules | sudo tee /etc/udev/rules.d/52-usb.rules
sudo usermod -a -G dialout "$USER"
sudo udevadm control --reload-rules
sudo udevadm trigger --attr-match=subsystem=usb
```
Then log out and log back in for the group changes to take effect.

See [uhubctl README](crates/uhubctl-sys/uhubctl/README.md) for more details.
