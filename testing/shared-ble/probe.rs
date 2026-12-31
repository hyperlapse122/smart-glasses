use recorders_core::{GattProfile, Peripheral, PlatformError, WriteKind, async_trait};
use smart_glasses::{Ble, Error};
use std::sync::{Arc, Mutex};
#[derive(Clone, Default)]
struct Radio(Arc<Mutex<Vec<(u8, String, Vec<u8>)>>>);
impl Radio {
    fn send(&self, peer: u8, uuid: String, data: Vec<u8>) {
        self.0.lock().unwrap().push((peer, uuid, data))
    }
}
struct Recorder(Radio, Mutex<Option<GattProfile>>);
#[async_trait]
impl Peripheral for Recorder {
    async fn connect(&self, profile: GattProfile) -> Result<(), PlatformError> {
        *self.1.lock().unwrap() = Some(profile);
        Ok(())
    }
    async fn disconnect(&self) -> Result<(), PlatformError> {
        self.1.lock().unwrap().take();
        Ok(())
    }
    async fn write(&self, data: Vec<u8>, _: WriteKind) -> Result<(), PlatformError> {
        let p = self.1.lock().unwrap();
        self.0.send(
            2,
            p.as_ref().ok_or(PlatformError::Disconnected)?.write.clone(),
            data,
        );
        Ok(())
    }
    async fn max_write(&self, _: WriteKind) -> Result<u32, PlatformError> {
        Err(PlatformError::Disconnected)
    }
    async fn receive(&self) -> Result<Vec<u8>, PlatformError> {
        Err(PlatformError::Disconnected)
    }
    async fn read(&self, _: String, _: String) -> Result<Vec<u8>, PlatformError> {
        Err(PlatformError::Disconnected)
    }
}
impl Ble for Radio {
    fn write(&mut self, p: u8, c: u16, b: &[u8]) -> Result<(), Error> {
        self.send(
            p,
            format!("00002760-08c2-11e1-9073-0e8ac72e{c:04x}"),
            b.to_vec(),
        );
        Ok(())
    }
    fn connect(&mut self, _: u8, _: bool, _: u16) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    fn receive(&mut self, _: u8, _: u16) -> Result<Option<Vec<u8>>, Error> {
        Err(Error::Unsupported)
    }
    fn disconnect(&mut self, _: u8) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
}
fn main() {
    let mut radio = Radio::default();
    let recorder = Recorder(radio.clone(), Mutex::default());
    futures_lite::future::block_on(async {
        recorder
            .connect(GattProfile {
                service: "service".into(),
                write: "recorder".into(),
                notify: "input".into(),
            })
            .await
            .unwrap();
        recorder
            .write(vec![1], WriteKind::WithResponse)
            .await
            .unwrap();
    });
    radio.write(0, 0x5401, &[2]).unwrap();
    radio.write(1, 0x7401, &[3]).unwrap();
    let writes = radio.0.lock().unwrap();
    assert_eq!(writes.iter().map(|w| w.0).collect::<Vec<_>>(), [2, 0, 1]);
    assert_ne!(writes[1].1, writes[2].1);
    println!("1 radio, 3 peers, 3 routed writes");
}
