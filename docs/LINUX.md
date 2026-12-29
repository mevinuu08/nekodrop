# The AirDrop engine on Linux (experimental)

Only the engine, `rust/crates/nekodrop-airdrop`, runs on Linux: a program without a window that reads JSON commands and prints JSON events. The nekodrop app, its service and its radio programs are for Windows. On Linux other programs do that work:

| Piece | Windows | Linux |
|---|---|---|
| Apple Wi-Fi link (`awdl0`) | `awdld` and a nekodrop radio | [OWL](https://github.com/seemoo-lab/owl), installed separately |
| Bluetooth wake-up | WinRT | BlueZ over D-Bus |
| AirDrop itself | this engine | the same engine |

> **No transfer with a real iPhone, iPad or Mac has been confirmed on Linux yet.** See [what is untested](#what-is-untested).

## Check the Wi-Fi card first

OWL needs *active* monitor mode, which many laptop cards do not have:

```sh
iw phy | grep -i "active monitor"
```

`Device supports active monitor (which will ACK incoming frames)` is what you want. No output means that OWL may be slow or may not work. OWL also needs channel 6, 44 or 149 to be allowed in your country (`iw list`, not `disabled` or `no IR`). It does not work in a virtual machine without passing the card through.

**OWL turns normal Wi-Fi off while it runs.** Use Ethernet if you need the network, and do not start it over an SSH session that uses this card.

## Run it

You need BlueZ (`bluetoothd`) with Bluetooth on, a built OWL (see its README), and Rust.

```sh
cargo build --release --manifest-path rust/Cargo.toml --locked -p nekodrop-airdrop
```

Start OWL in one terminal, with your card's name:

```sh
sudo owl -i wlan0 -c 44
```

Make a certificate once. The engine can make its own, but on Linux that one is ECDSA instead of the RSA one used on Windows:

```sh
K=~/.local/share/nekodrop/keys; mkdir -p "$K"
openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -subj "/CN=AirDrop receiver" \
  -keyout "$K/key.self-signed.pem" -out "$K/certificate.self-signed.pem"
```

Start the engine in another terminal, without `sudo`:

```sh
NEKODROP_BLE_STANDBY=1 rust/target/release/nekodrop-airdrop --keys ~/.local/share/nekodrop/keys --outdir ~/Downloads
```

`{"event":"link","up":true}` means it found `awdl0`. On the iPhone, set AirDrop to *Everyone for 10 Minutes*. Then type commands, one per line:

```json
{"do":"look","on":true}
{"do":"send","id":"1","peer":"<id from a peer event>","files":["/full/path/photo.jpg"]}
{"do":"answer","id":"<id from an asked event>","accept":true}
{"do":"quit"}
```

A firewall must let TCP 8771 and UDP 5353 in on `awdl0`. To get normal Wi-Fi back, stop OWL and restart your network manager (`sudo systemctl restart NetworkManager`).

## If the beacon does not start

The `looking` event has the reason in `why`:

- `Bluetooth is turned off`: turn it on, or `rfkill unblock bluetooth`.
- `no Bluetooth adapter that can advertise`: the adapter cannot advertise over Bluetooth LE.
- `org.bluez.Error.NotPermitted`: other programs use every advertising slot. The engine tries again by itself.

Older BlueZ versions ignore the requested 100 ms advertising interval and use the kernel's 1.28 s, so a phone may take longer to appear.

## What is untested

- Any transfer with an Apple device, and OWL together with this engine.
- The beacon on a real Bluetooth adapter. The test uses a stand-in for `bluetoothd`.
- Whether iPhones accept the engine's own ECDSA certificate.
- Apple ID (Contacts Only) identities.

`cargo test -p nekodrop-airdrop` needs `dbus-daemon`. `scripts/test-airdrop-loopback.py <engine>` sends files between two engines on one computer and compares hashes.
