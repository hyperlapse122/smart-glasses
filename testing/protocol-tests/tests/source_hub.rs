use even_protocol::g2::{hub, services::evenhub_create_image_page};
use serde_json::json;

mod common;

#[test]
fn image_container_count_restricted_before_encoding() {
    common::require_bundled_schema();
    for n in [0, 5] {
        let images = json!(vec![json!({}); n]);
        assert!(evenhub_create_image_page("bad", &images, 10000, 0, 0).is_err());
        assert!(hub::rebuild_image_page("bad", &images, 0).is_err());
    }
}
