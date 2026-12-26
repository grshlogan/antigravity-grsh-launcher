use crate::{model::CoreStatus, theme::PanelPalette};
use gpui_kit::{
    AnyElement, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, component::v_flex, div, px,
};

#[derive(Debug, Default, PartialEq, Eq)]
struct Diagnostics {
    link: Option<String>,
    slow_auto: bool,
    disconnects: Option<u32>,
}

fn diagnostics(status: &CoreStatus) -> Diagnostics {
    if status.hotspot_state == "unavailable" {
        return Diagnostics::default();
    }
    let speed = status.hotspot_link_speed_mbps.filter(|&speed| speed > 0);
    let band = match status.hotspot_active_band.as_deref() {
        Some("5ghz") => Some("5 GHz"),
        Some("2.4ghz") => Some("2.4 GHz"),
        Some("auto") => Some("实际频段未报告（自动）"),
        _ => None,
    };
    let link = match (speed, band) {
        (Some(speed), Some(band)) => Some(format!("无线链路 {speed} Mbps · {band}")),
        (Some(speed), None) => Some(format!("无线链路 {speed} Mbps")),
        (None, Some(band)) => Some(format!("无线频段：{band}")),
        (None, None) => None,
    };
    Diagnostics {
        link,
        slow_auto: status.hotspot_band == "auto"
            && status.hotspot_band_5ghz_supported == Some(true)
            && speed.is_some_and(|speed| speed <= 300),
        disconnects: status.hotspot_recent_11004_count.filter(|&count| count > 0),
    }
}

pub(crate) fn render_hotspot_diagnostics(
    id: &'static str,
    status: &CoreStatus,
    palette: PanelPalette,
) -> Option<AnyElement> {
    let Diagnostics {
        link,
        slow_auto,
        disconnects,
    } = diagnostics(status);
    let mut hints = Vec::with_capacity(2);
    if slow_auto {
        hints.push("当前自动选频链路较慢；若设备及地区支持，可停用热点后试用 5 GHz。".into());
    }
    if let Some(count) = disconnects {
        hints.push(format!(
            "近期检测到 {count} 次 WLAN 快速断连事件；可检查频段、无线网卡驱动和电源管理。"
        ));
    }
    if link.is_none() && hints.is_empty() {
        return None;
    }
    let link = link
        .into_iter()
        .map(|label| div().text_color(palette.text_secondary).child(label));
    Some(
        v_flex()
            .id(id)
            .role(Role::Status)
            .aria_label("移动热点无线诊断")
            .test_support()
            .w_full()
            .px(px(10.))
            .py(px(4.))
            .gap(px(2.))
            .text_size(px(11.))
            .children(link)
            .children(
                hints
                    .into_iter()
                    .map(|hint| div().text_color(palette.warning_fg).child(hint)),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn additive_hotspot_fields_are_nullable_and_slow_auto_hint_is_conditional() {
        let missing: CoreStatus = serde_json::from_value(json!({})).unwrap();
        assert_eq!(diagnostics(&missing), Diagnostics::default());
        let nullable: CoreStatus = serde_json::from_value(json!({
            "link_speed_mbps": null, "active_band": null,
            "band_5ghz_supported": null, "recent_11004_count": null,
        }))
        .unwrap();
        assert_eq!(diagnostics(&nullable), Diagnostics::default());
        let mut status: CoreStatus = serde_json::from_value(json!({
            "hotspot_running": true, "hotspot_state": "on", "hotspot_band": "auto",
            "link_speed_mbps": 300, "active_band": "2.4ghz",
            "band_5ghz_supported": true, "recent_11004_count": 2,
        }))
        .unwrap();
        assert_eq!(
            diagnostics(&status),
            Diagnostics {
                link: Some("无线链路 300 Mbps · 2.4 GHz".into()),
                slow_auto: true,
                disconnects: Some(2),
            }
        );
        status.hotspot_link_speed_mbps = Some(301);
        assert!(!diagnostics(&status).slow_auto);
        status.hotspot_link_speed_mbps = Some(300);
        status.hotspot_band = "2.4ghz".into();
        assert!(!diagnostics(&status).slow_auto);
        status.hotspot_state = "unavailable".into();
        assert_eq!(diagnostics(&status), Diagnostics::default());
    }
}
