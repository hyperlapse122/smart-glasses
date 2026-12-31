# smart-glasses

Use one Rust interaction for smart glasses with different displays and inputs.
Your app chooses a driver and supplies the platform Bluetooth adapter.

| Feature | What the app can use |
| --- | --- |
| Default | The `Glasses` and `Ble` traits, device capabilities, input events and errors |
| `even` | The G2 tutorial driver and the full G2 and R1 host session |
| `uniffi` | Swift and Kotlin exports for the selected features |

## Show a page and check for a tap

Pass a connected device to the part of the app that handles input. A poll
returns `Ok(None)` when no input is ready. Call it again on the next turn of
the event loop.

```rust
use smart_glasses::{Error, Glasses, Input};

fn show_greeting(device: &mut dyn Glasses) -> Result<(), Error> {
    device.show("Hello")
}

fn tapped(device: &mut dyn Glasses) -> Result<bool, Error> {
    Ok(matches!(device.poll()?, Some(Input::Tap)))
}
```

The caller owns the connection. Call `disconnect` even after a failed
`connect`. A driver may still have an open link. Keep the driver until
cleanup succeeds.

## Choose the G2 integration

With `even` enabled, construct `smart_glasses::even::Driver::new(adapter)`
for the tutorial. The adapter handles bonding and returns ready links.
The simulator accepts one `Hello` page per connection and supplies one tap.

For physical glasses, use `smart_glasses::even::session`. The
[host session guide](https://github.com/hyperlapse122/smart-glasses/blob/main/docs/session.md)
covers discovery, connection events and the effects your app executes.

## Generate Swift and Kotlin bindings

Enable `uniffi` and add UniFFI to the app crate. Call
`uniffi::setup_scaffolding!()` followed by `smart_glasses::export_bindings!()`
once in the app library. Generate both languages from that library. The
[sample app](https://github.com/hyperlapse122/smart-glasses/tree/main/testing/app/consumer)
shows how to expose your own types alongside the shared bindings.
