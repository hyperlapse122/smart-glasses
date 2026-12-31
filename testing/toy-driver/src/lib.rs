use smart_glasses::{Capabilities, Error, Glasses, Input};
#[derive(Default)]
pub struct Single {
    link: Option<Display>,
}
#[derive(Default)]
struct Display {
    text: String,
    pending_tap: bool,
}
impl Glasses for Single {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            width: 320,
            height: 160,
            microphone: false,
        }
    }
    fn connect(&mut self) -> Result<(), Error> {
        if self.link.is_some() {
            return Err(Error::InvalidState);
        }
        self.link = Some(Display::default());
        Ok(())
    }
    fn show(&mut self, text: &str) -> Result<(), Error> {
        let display = self.link.as_mut().ok_or(Error::InvalidState)?;
        display.text = text.to_owned();
        display.pending_tap = true;
        Ok(())
    }
    fn poll(&mut self) -> Result<Option<Input>, Error> {
        let display = self.link.as_mut().ok_or(Error::InvalidState)?;
        Ok(std::mem::take(&mut display.pending_tap).then_some(Input::Tap))
    }
    fn disconnect(&mut self) -> Result<(), Error> {
        self.link = None;
        Ok(())
    }
}
