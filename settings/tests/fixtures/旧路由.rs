//! Historical two-route sample is test data, never the production default catalog.
use ag_settings::{RouteBinding, Settings};
pub fn settings() -> Settings {
    Settings {
        routes: vec![
            RouteBinding {
                id: "home".into(),
                first_hop: "xhttp-reality-vless".into(),
                second_hop: "ss2022".into(),
                label: "XHTTP + REALITY → SS2022 HOME".into(),
                config: "proxy/config.yaml".into(),
                proxy_name: "DEMO-HOME".into(),
                expected_exit: String::new(),
            },
            RouteBinding {
                id: "direct-demo".into(),
                first_hop: "xhttp-reality-vless".into(),
                second_hop: "none".into(),
                label: "XHTTP + REALITY → Direct".into(),
                config: "proxy/demo-direct.yaml".into(),
                proxy_name: "DEMO-DIRECT".into(),
                expected_exit: String::new(),
            },
        ],
        ..Settings::default()
    }
}
