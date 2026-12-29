// SPDX-License-Identifier: GPL-2.0-only
//! The Linux beacon against a stand-in for bluetoothd on a private D-Bus: no
//! adapter, no root, and the machine's own Bluetooth stays untouched. Needs
//! `dbus-daemon` (package `dbus`). One test, because the bus address is a
//! process-wide environment variable and so is the beacon.
#![cfg(target_os = "linux")]
use nekodrop_airdrop::beacon::{waits_for_room, Beacon, GAP};
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use zbus::blocking::connection::{Builder, Connection};
use zbus::message::Header;
use zbus::zvariant::{ObjectPath, OwnedValue};

const HCI: &str = "/org/bluez/hci0";
const ADVERT: &str = "org.bluez.LEAdvertisement1";

struct Bus(Child);
impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn private_bus() -> (Bus, String) {
    let mut child = Command::new("dbus-daemon")
        .args(["--session", "--nofork", "--nopidfile", "--print-address=1"])
        .stdout(Stdio::piped())
        .spawn()
        .expect("dbus-daemon is needed (package dbus)");
    let mut address = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut address).unwrap();
    (Bus(child), address.trim().to_string())
}

/// What the stand-in has on the air, and all it ever had.
#[derive(Default)]
struct Air {
    active: Vec<(String, String)>,
    properties: Vec<HashMap<String, OwnedValue>>,
    full: bool,
}

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.bluez.Error")]
enum BluezError {
    #[zbus(error)]
    ZBus(zbus::Error),
    NotPermitted(String),
    DoesNotExist(String),
}

struct Manager(Arc<Mutex<Air>>);

#[zbus::interface(name = "org.bluez.LEAdvertisingManager1")]
impl Manager {
    async fn register_advertisement(
        &self,
        advertisement: ObjectPath<'_>,
        _options: HashMap<String, OwnedValue>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &zbus::Connection,
    ) -> Result<(), BluezError> {
        if self.0.lock().unwrap().full {
            return Err(BluezError::NotPermitted("Maximum advertisements reached".into()));
        }
        let owner = header.sender().unwrap().to_string();
        // Like bluetoothd: read the object back before answering.
        let reply = bus
            .call_method(Some(owner.as_str()), advertisement.as_str(), Some("org.freedesktop.DBus.Properties"), "GetAll", &(ADVERT,))
            .await?;
        let body = reply.body();
        let properties: HashMap<String, OwnedValue> = body.deserialize()?;
        let mut air = self.0.lock().unwrap();
        air.active.push((owner, advertisement.to_string()));
        air.properties.push(properties);
        Ok(())
    }

    fn unregister_advertisement(
        &self,
        advertisement: ObjectPath<'_>,
        #[zbus(header)] header: Header<'_>,
    ) -> Result<(), BluezError> {
        let who = (header.sender().unwrap().to_string(), advertisement.to_string());
        let mut air = self.0.lock().unwrap();
        let before = air.active.len();
        air.active.retain(|a| *a != who);
        if air.active.len() == before {
            return Err(BluezError::DoesNotExist("Does Not Exist".into()));
        }
        Ok(())
    }

    #[zbus(property)]
    fn active_instances(&self) -> u8 {
        self.0.lock().unwrap().active.len() as u8
    }
}

#[derive(Default)]
struct Power {
    on: bool,
    reads: usize,
}

struct Adapter(Arc<Mutex<Power>>);

#[zbus::interface(name = "org.bluez.Adapter1")]
impl Adapter {
    #[zbus(property)]
    fn powered(&self) -> bool {
        let mut power = self.0.lock().unwrap();
        power.reads += 1;
        power.on
    }
}

fn bluetoothd(air: &Arc<Mutex<Air>>, power: &Arc<Mutex<Power>>) -> Connection {
    Builder::system()
        .unwrap()
        .serve_at("/", zbus::fdo::ObjectManager)
        .unwrap()
        .serve_at(HCI, Adapter(power.clone()))
        .unwrap()
        .serve_at(HCI, Manager(air.clone()))
        .unwrap()
        .name("org.bluez")
        .unwrap()
        .build()
        .unwrap()
}

fn switch(bluetoothd: &Connection, power: &Arc<Mutex<Power>>, on: bool) {
    power.lock().unwrap().on = on;
    let adapter = bluetoothd.object_server().interface::<_, Adapter>(HCI).unwrap();
    zbus::block_on(adapter.get().powered_changed(adapter.signal_emitter())).unwrap();
}

fn until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + GAP + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn the_beacon_follows_bluez() {
    let (_bus, address) = private_bus();
    std::env::set_var("DBUS_SYSTEM_BUS_ADDRESS", &address);
    std::env::remove_var("NEKODROP_IDENTITY");
    std::env::remove_var("NEKODROP_BEACON_STANDBY_S");

    let air = Arc::new(Mutex::new(Air::default()));
    let power = Arc::new(Mutex::new(Power { on: true, reads: 0 }));
    let daemon = bluetoothd(&air, &power);
    // The stand-in reads its own properties while it sets up.
    power.lock().unwrap().reads = 0;
    let on_air = || air.lock().unwrap().active.len();
    let starts = || air.lock().unwrap().properties.len();

    let beacon = Beacon::acquire(true);
    assert!(beacon.on, "{}", beacon.said);
    assert_eq!((on_air(), starts()), (1, 1));
    {
        let air = air.lock().unwrap();
        let p = &air.properties[0];
        assert_eq!(<&str>::try_from(&p["Type"]).unwrap(), "broadcast");
        let data: HashMap<u16, OwnedValue> = p["ManufacturerData"].clone().try_into().unwrap();
        let apple: Vec<u8> = data[&0x004C].clone().try_into().unwrap();
        assert_eq!(apple.len(), 20);
        assert_eq!(&apple[..11], &[0x05, 0x12, 0, 0, 0, 0, 0, 0, 0, 0, 0x01]);
    }

    // A re-pulse is a silent gap, then a new start.
    let epoch = beacon.epoch();
    assert!(beacon.repulse());
    until("silence before a re-pulse", || on_air() == 0);
    let silent = Instant::now();
    until("a new start after a re-pulse", || on_air() == 1);
    assert!(silent.elapsed() >= GAP - Duration::from_millis(300), "{:?}", silent.elapsed());
    until("the next epoch", || beacon.epoch() == epoch + 1);
    assert_eq!(starts(), 2);

    // Held during a bulk transfer, and nothing starts by itself.
    assert!(beacon.hold(true));
    until("silence while held", || on_air() == 0);
    std::thread::sleep(GAP + Duration::from_secs(1));
    assert_eq!((on_air(), starts()), (0, 2));
    assert!(beacon.hold(false));
    until("a start after the hold", || on_air() == 1);
    // Seconds on the air cost bluetoothd nothing: one look at the adapter a start.
    assert_eq!(power.lock().unwrap().reads, starts());

    // bluetoothd dropped it: the beacon notices and comes back.
    let (owner, path) = air.lock().unwrap().active.pop().unwrap();
    daemon.call_method(Some(owner.as_str()), path.as_str(), Some(ADVERT), "Release", &()).unwrap();
    until("a start after a release", || on_air() == 1);

    // Off and straight on again, between two looks of the beacon.
    air.lock().unwrap().active.clear();
    switch(&daemon, &power, false);
    switch(&daemon, &power, true);
    until("a start after a power cycle", || on_air() == 1);

    // bluetoothd crashed and a new one took over.
    daemon.close().unwrap();
    air.lock().unwrap().active.clear();
    let daemon = bluetoothd(&air, &power);
    until("a start with the new bluetoothd", || on_air() == 1);
    assert_eq!(starts(), 6);

    drop(beacon);
    assert_eq!(on_air(), 0);

    // No room for another advertisement: say so, so the client can make room.
    air.lock().unwrap().full = true;
    let asked = Instant::now();
    let refused = Beacon::acquire(true);
    assert!(!refused.on && waits_for_room(&refused.said), "{}", refused.said);
    air.lock().unwrap().full = false;

    switch(&daemon, &power, false);
    let off = Beacon::acquire(true);
    assert!(!off.on && off.said.contains("Bluetooth is turned off"), "{}", off.said);
    assert!(!waits_for_room(&off.said));
    // Neither changes within a second, so neither is tried again here.
    assert!(asked.elapsed() < Duration::from_secs(1), "{:?}", asked.elapsed());
    assert_eq!(on_air(), 0);
}
