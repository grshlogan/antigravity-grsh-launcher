use crate::{state::ConnectionEntry, theme::PanelPalette};
use gpui_kit::{
    App, Context, InteractiveElement as _, IntoElement, ParentElement as _, SharedString, Stateful,
    Styled as _, TextAlign, Window,
    component::{
        ActiveTheme as _,
        table::{Column, TableDelegate, TableState},
    },
    div, px,
};

pub struct ConnectionsTableDelegate {
    rows: Vec<ConnectionEntry>,
    monitor_online: bool,
    has_filter: bool,
    columns: Vec<Column>,
}

impl ConnectionsTableDelegate {
    pub fn new() -> Self {
        let columns = vec![
            Column::new("destination", "目标地址")
                .width(px(310.))
                .min_width(px(180.))
                .movable(false),
            Column::new("network", "协议")
                .width(px(64.))
                .min_width(px(56.))
                .movable(false)
                .resizable(false),
            Column::new("chain", "出站链路")
                .width(px(140.))
                .min_width(px(110.))
                .movable(false),
            Column::new("rule", "匹配规则")
                .width(px(210.))
                .min_width(px(130.))
                .movable(false),
            Column::new("upload", "上传")
                .width(px(86.))
                .min_width(px(72.))
                .text_right()
                .movable(false),
            Column::new("download", "下载")
                .width(px(92.))
                .min_width(px(76.))
                .text_right()
                .movable(false),
        ];
        Self {
            rows: Vec::new(),
            monitor_online: false,
            has_filter: false,
            columns,
        }
    }

    pub fn set_rows(&mut self, rows: Vec<ConnectionEntry>, monitor_online: bool, has_filter: bool) {
        self.rows = rows;
        self.monitor_online = monitor_online;
        self.has_filter = has_filter;
    }

    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    pub fn rows(&self) -> &[ConnectionEntry] {
        &self.rows
    }
}

impl Default for ConnectionsTableDelegate {
    fn default() -> Self {
        Self::new()
    }
}

impl TableDelegate for ConnectionsTableDelegate {
    fn columns_count(&self, _cx: &App) -> usize {
        self.columns.len()
    }

    fn rows_count(&self, _cx: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col_ix: usize, _cx: &App) -> Column {
        self.columns[col_ix].clone()
    }

    fn render_th(
        &mut self,
        col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let palette = PanelPalette::of(cx);
        let col = &self.columns[col_ix];
        let mut cell = div()
            .w_full()
            .text_xs()
            .text_color(palette.text_muted)
            .child(col.name.clone());
        if col.align == TextAlign::Right {
            cell = cell.flex().justify_end();
        }
        cell
    }

    fn render_tr(
        &mut self,
        row_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<gpui_kit::Div> {
        let palette = PanelPalette::of(cx);
        div()
            .id(("conn-row", row_ix))
            .bg(palette.surface)
            .border_b_1()
            .border_color(palette.border_default)
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let palette = PanelPalette::of(cx);
        let mono = cx.theme().mono_font_family.clone();
        let Some(row) = self.rows.get(row_ix) else {
            return div().into_any_element();
        };

        match col_ix {
            0 => div()
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .font_family(mono)
                .text_xs()
                .text_color(palette.text_primary)
                .child(row.destination.clone())
                .into_any_element(),
            1 => {
                let is_udp = row.network.eq_ignore_ascii_case("UDP");
                let (bg, border, fg) = if is_udp {
                    (palette.info_bg, palette.info_border, palette.info_fg)
                } else {
                    (
                        palette.surface_subtle,
                        palette.border_default,
                        palette.text_secondary,
                    )
                };
                div()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .px(px(7.))
                            .py(px(1.))
                            .rounded(px(4.))
                            .bg(bg)
                            .border_1()
                            .border_color(border)
                            .font_family(mono)
                            .text_size(px(11.))
                            .text_color(fg)
                            .child(row.network.clone()),
                    )
                    .into_any_element()
            }
            2 => {
                let is_direct = row.chain.eq_ignore_ascii_case("DIRECT") || row.chain == "—";
                let (bg, border, fg) = if is_direct {
                    (
                        palette.surface_subtle,
                        palette.border_default,
                        palette.text_secondary,
                    )
                } else {
                    (
                        palette.success_bg,
                        palette.success_border,
                        palette.success_fg,
                    )
                };
                div()
                    .flex()
                    .items_center()
                    .min_w_0()
                    .child(
                        div()
                            .max_w_full()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .px(px(8.))
                            .py(px(1.))
                            .rounded(px(999.))
                            .bg(bg)
                            .border_1()
                            .border_color(border)
                            .font_family(mono)
                            .text_size(px(11.))
                            .text_color(fg)
                            .child(row.chain.clone()),
                    )
                    .into_any_element()
            }
            3 => div()
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .font_family(mono)
                .text_size(px(11.))
                .text_color(palette.text_muted)
                .child(row.rule.clone())
                .into_any_element(),
            4 => div()
                .w_full()
                .flex()
                .justify_end()
                .font_family(mono)
                .text_xs()
                .text_color(palette.info_fg)
                .child(row.upload.clone())
                .into_any_element(),
            5 => div()
                .w_full()
                .flex()
                .justify_end()
                .font_family(mono)
                .text_xs()
                .text_color(palette.success_fg)
                .child(row.download.clone())
                .into_any_element(),
            _ => div().into_any_element(),
        }
    }

    fn cell_label(&self, row_ix: usize, col_ix: usize, _cx: &App) -> Option<SharedString> {
        let row = self.rows.get(row_ix)?;
        let value = match col_ix {
            0 => row.destination.as_str(),
            1 => row.network.as_str(),
            2 => row.chain.as_str(),
            3 => row.rule.as_str(),
            4 => row.upload.as_str(),
            5 => row.download.as_str(),
            _ => return None,
        };
        Some(SharedString::from(value.to_string()))
    }

    fn render_empty(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let palette = PanelPalette::of(cx);
        let (title, detail) = if !self.monitor_online {
            ("核心未连接", "启动专属核心后，这里将按累计流量展示活动连接")
        } else if self.has_filter {
            ("没有匹配的连接", "调整搜索关键字或协议筛选条件后重试")
        } else {
            ("暂无活动连接", "当前专属核心没有进行中的连接")
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(4.))
            .py(px(36.))
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(palette.text_secondary)
                    .child(title),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(palette.text_muted)
                    .child(detail),
            )
            .into_any_element()
    }
}
