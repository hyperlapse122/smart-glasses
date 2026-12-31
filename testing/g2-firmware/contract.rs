include!("../contract.rs");
use smart_glasses::Error;
struct Hardware {
    host: Emulator,
    phone: Phone,
    visible: bool,
    tap: Option<Vec<u8>>,
}
fn run(e: &Emulator, name: &str, args: Value) -> Value {
    serde_json::from_str(&e.command(name.into(), args.to_string()).unwrap()).unwrap()
}
const ROLES: [Role; 2] = [Role::G2Left, Role::G2Right];
impl Fixture for Hardware {
    fn connected(&self) -> [bool; 2] {
        ROLES.map(|role| {
            self.phone
                .session
                .snapshot()
                .links
                .iter()
                .any(|l| l.role == role && l.phase == LinkPhase::Ready)
        })
    }
    fn page_visible(&self) -> bool {
        self.visible
    }
    fn tap_and_advance(&mut self) {
        let since = run(&self.host, "last_event_seq", json!({}));
        run(&self.host, "g2.click", json!({}));
        run(&self.host, "advance", json!({"ms":500}));
        let events = run(&self.host, "events", json!({"since":since}));
        assert!(events.as_array().unwrap().iter().any(|e| {
            e["channel"] == "uart"
                && e["data"]["line"]
                    .as_str()
                    .is_some_and(|s| s.contains("SINGLE_CLICK(0)"))
        }));
        while self.phone.tap.is_none() {
            self.phone.receive();
        }
        self.tap = self.phone.tap.take();
    }
}
impl Ble for Hardware {
    fn connect(&mut self, peer: u8, bond: bool, ch: u16) -> Result<(), Error> {
        assert!(bond);
        assert_eq!(ch, 0x5402);
        let role = ROLES[peer as usize];
        let d = self
            .phone
            .session
            .snapshot()
            .devices
            .into_iter()
            .find(|d| d.role == role)
            .unwrap();
        self.phone.session.connect(role, d.device_id).unwrap();
        if peer == 1 {
            loop {
                self.phone.dispatch();
                if self.connected() == [true, true] {
                    break;
                }
                self.phone.receive();
            }
        }
        Ok(())
    }
    fn write(&mut self, peer: u8, ch: u16, bytes: &[u8]) -> Result<(), Error> {
        assert_eq!((peer, ch), (1, 0x5401));
        let before = run(&self.host, "screenshot_4bpp", json!({}));
        self.phone.request(
            json!({"type":"write","connectionId":self.phone.connections[&Role::G2Right].0,
            "characteristic":"00002760-08c2-11e1-9073-0e8ac72e5401",
            "data":STANDARD.encode(bytes),"withResponse":false}),
        );
        run(&self.host, "advance", json!({"ms":1000}));
        let after = run(&self.host, "screenshot_4bpp", json!({}));
        assert_eq!(
            run(&self.host, "snapshot", json!({}))["g2"]["display_on"],
            true
        );
        use sha2::{Digest, Sha256};
        let pixels = STANDARD.decode(after.as_str().unwrap()).unwrap();
        assert_ne!(before, after);
        assert_eq!(
            Sha256::digest(pixels)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>(),
            "a25f44f1e0d2462e0bfff27cc283c67aa4c8233129ac17ab1afe3ebca6cdcba4"
        );
        self.visible = true;
        Ok(())
    }
    fn receive(&mut self, peer: u8, ch: u16) -> Result<Option<Vec<u8>>, Error> {
        assert_eq!((peer, ch), (1, 0x5402));
        Ok(self.tap.take())
    }
    fn disconnect(&mut self, peer: u8) -> Result<(), Error> {
        let role = ROLES[usize::from(peer)];
        self.phone.session.disconnect(role).unwrap();
        self.phone.dispatch();
        let state = self.phone.session.snapshot();
        assert!(
            state
                .links
                .iter()
                .any(|link| link.role == role && link.phase == LinkPhase::Idle)
        );
        assert!(!self.phone.connections.contains_key(&role));
        if !self.connected().contains(&true) {
            assert!(state.links.iter().all(|link| link.phase == LinkPhase::Idle));
            assert!(self.phone.connections.is_empty());
        }
        Ok(())
    }
}
#[test]
fn dual_lens_contract() {
    let storage = firmware_storage();
    let (host, phone) = live_phone(storage.path());
    assert_eq!(run(&host, "status", json!({}))["executes_firmware"], true);
    contract(Hardware {
        host,
        phone,
        visible: false,
        tap: None,
    })
}
