use crate::config::{LauncherConfig, Rgba};
use crate::desktop::AppRegistry;
use crate::search::{ResultItem, SearchMode};
use crate::svg_icon::decode_raster_to_surface;
use pangocairo::cairo::{Context, ImageSurface, Operator};
use pangocairo::pango::{self, EllipsizeMode, FontDescription};
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, Default)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn contains(self, px: f64, py: f64) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }
}

#[derive(Debug, Default)]
pub struct UiLayout {
    pub dock: Rect,
    pub search_bar: Rect,
    pub clear_btn: Rect,
    pub items: Vec<(usize, Rect)>,
    pub prev_damage_top_y: f64,
}

pub struct UiState {
    pub query: String,
    pub cursor: usize, // byte offset (always on char boundary)
    pub results: Vec<ResultItem>,
    pub selected: usize,
    pub hovered: Option<usize>,
    pub scroll: usize,
    pub mode: SearchMode,
    pub calc_result: String,
    pub calc_pending: bool,
    pub anim_progress: f64,
    pub wallpaper_thumbs: HashMap<PathBuf, Option<ImageSurface>>,
}

impl UiState {
    pub fn new() -> Self {
        Self {
            query: String::new(),
            cursor: 0,
            results: Vec::new(),
            selected: 0,
            hovered: None,
            scroll: 0,
            mode: SearchMode::Apps,
            calc_result: String::new(),
            calc_pending: false,
            anim_progress: 0.0,
            wallpaper_thumbs: HashMap::new(),
        }
    }

    pub fn visible_cap(&self, cfg: &LauncherConfig, screen_h: f64) -> usize {
        let item_h = 50.0;
        let spacing = 4.0;
        let max_list_h = (screen_h * 0.50 - 76.0).max(item_h);
        let fit = ((max_list_h + spacing) / (item_h + spacing)).floor().max(1.0) as usize;
        cfg.max_shown.min(fit)
    }

    pub fn clamp_selection(&mut self, visible_cap: usize) {
        if self.results.is_empty() {
            self.selected = 0;
            self.scroll = 0;
            return;
        }
        if self.selected >= self.results.len() {
            self.selected = self.results.len() - 1;
        }
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + visible_cap {
            self.scroll = self.selected + 1 - visible_cap;
        }
        let max_scroll = self.results.len().saturating_sub(visible_cap);
        if self.scroll > max_scroll {
            self.scroll = max_scroll;
        }
    }
}

fn set_rgba(cr: &Context, c: Rgba, alpha_mul: f64) {
    cr.set_source_rgba(c.r, c.g, c.b, (c.a * alpha_mul).clamp(0.0, 1.0));
}

fn rounded_rect(cr: &Context, x: f64, y: f64, w: f64, h: f64, r_tl: f64, r_tr: f64, r_br: f64, r_bl: f64) {
    use std::f64::consts::FRAC_PI_2;
    let r_tl = r_tl.min(w * 0.5).min(h * 0.5);
    let r_tr = r_tr.min(w * 0.5).min(h * 0.5);
    let r_br = r_br.min(w * 0.5).min(h * 0.5);
    let r_bl = r_bl.min(w * 0.5).min(h * 0.5);

    cr.new_sub_path();
    cr.arc(x + w - r_tr, y + r_tr, r_tr, -FRAC_PI_2, 0.0);
    cr.arc(x + w - r_br, y + h - r_br, r_br, 0.0, FRAC_PI_2);
    cr.arc(x + r_bl, y + h - r_bl, r_bl, FRAC_PI_2, std::f64::consts::PI);
    cr.arc(x + r_tl, y + r_tl, r_tl, std::f64::consts::PI, 3.0 * FRAC_PI_2);
    cr.close_path();
}

fn draw_text(
    cr: &Context,
    text: &str,
    font_family: &str,
    px_size: f64,
    weight: pango::Weight,
    color: Rgba,
    alpha: f64,
    x: f64,
    y: f64,
    max_w: Option<f64>,
    center_y_in: Option<f64>,
) -> (f64, f64) {
    let layout = pangocairo::functions::create_layout(cr);
    let mut desc = FontDescription::from_string(font_family);
    desc.set_weight(weight);
    desc.set_absolute_size(px_size * (pango::SCALE as f64));
    layout.set_font_description(Some(&desc));
    layout.set_text(text);
    if let Some(w) = max_w {
        layout.set_width((w.max(1.0) * (pango::SCALE as f64)) as i32);
        layout.set_ellipsize(EllipsizeMode::End);
    }

    let (pw, ph) = layout.pixel_size();
    let draw_y = match center_y_in {
        Some(box_h) => y + (box_h - ph as f64) * 0.5,
        None => y,
    };

    cr.move_to(x, draw_y);
    set_rgba(cr, color, alpha);
    pangocairo::functions::show_layout(cr, &layout);
    (pw as f64, ph as f64)
}

pub fn render_frame(
    cr: &Context,
    screen_w: f64,
    screen_h: f64,
    cfg: &LauncherConfig,
    ui: &mut UiState,
    registry: &mut AppRegistry,
    layout_out: &mut UiLayout,
    full_clear: bool,
) -> (i32, i32, i32, i32) {
    let pad = 16.0;
    let item_h = 50.0;
    let item_gap = 4.0;
    let search_h = 44.0;

    let dock_w = 630.0f64.min((screen_w - 32.0).max(320.0));
    let dock_x = ((screen_w - dock_w) * 0.5).round();

    let visible_cap = ui.visible_cap(cfg, screen_h);
    ui.clamp_selection(visible_cap);

    let shown_count = if ui.results.is_empty() {
        1 // empty state row
    } else {
        ui.results.len().min(visible_cap)
    };
    let list_h = if ui.results.is_empty() {
        56.0
    } else {
        shown_count as f64 * item_h + (shown_count.saturating_sub(1)) as f64 * item_gap
    };

    let dock_h = pad + list_h + 12.0 + search_h + pad;
    let base_y = screen_h - dock_h;
    let slide_offset = (dock_h + 24.0) * (1.0 - ui.anim_progress);
    let dock_y = (base_y + slide_offset).round();
    let alpha = ui.anim_progress.clamp(0.0, 1.0);

    // Clear bounding box covering both previous frame and current frame
    let dmg_x = (dock_x - 4.0).max(0.0).floor() as i32;
    let dmg_w = ((dock_w + 8.0).min(screen_w - dmg_x as f64)).ceil() as i32;
    let cur_top = dock_y.min(screen_h) - 4.0;
    let dmg_top = if full_clear {
        0
    } else {
        cur_top.min(layout_out.prev_damage_top_y).max(0.0).floor() as i32
    };
    let dmg_h = (screen_h as i32 - dmg_top).max(1);

    cr.save().ok();
    cr.set_operator(Operator::Source);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
    if full_clear {
        let _ = cr.paint();
    } else {
        cr.rectangle(dmg_x as f64, dmg_top as f64, dmg_w as f64, dmg_h as f64);
        let _ = cr.fill();
    }
    cr.restore().ok();

    layout_out.prev_damage_top_y = cur_top.max(0.0);
    layout_out.items.clear();

    if alpha <= 0.001 || dock_y >= screen_h {
        layout_out.dock = Rect::default();
        return (dmg_x, dmg_top, dmg_w, dmg_h);
    }

    layout_out.dock = Rect {
        x: dock_x,
        y: dock_y,
        w: dock_w,
        h: dock_h,
    };

    cr.save().ok();
    cr.set_operator(Operator::Over);

    // Clip to screen bottom so slide-out doesn't wrap
    cr.rectangle(0.0, 0.0, screen_w, screen_h);
    cr.clip();

    // Dock background (top-left/right 18px rounded, bottom flush 0px)
    rounded_rect(cr, dock_x, dock_y, dock_w, dock_h + 2.0, 18.0, 18.0, 0.0, 0.0);
    set_rgba(cr, cfg.theme.surface_container, cfg.theme.bg_alpha * alpha);
    let _ = cr.fill_preserve();

    // Subtle 1px Material primary border
    cr.set_line_width(1.0);
    set_rgba(cr, cfg.theme.primary, 0.25 * alpha);
    let _ = cr.stroke();

    // List area
    let list_x = dock_x + pad;
    let list_y = dock_y + pad;
    let list_w = dock_w - pad * 2.0;

    if ui.results.is_empty() {
        let icon_txt = if ui.mode == SearchMode::Wallpaper {
            "wallpaper_slideshow"
        } else {
            "manage_search"
        };
        let msg = if ui.mode == SearchMode::Wallpaper {
            "No wallpapers found"
        } else {
            "No results"
        };
        let sub = if ui.mode == SearchMode::Wallpaper {
            "Check wallpaperDir in ~/.config/caelestia/shell.json"
        } else {
            "Try searching for something else"
        };
        let cx = list_x + list_w * 0.5 - 120.0;
        draw_text(
            cr,
            icon_txt,
            "Material Symbols Rounded",
            28.0,
            pango::Weight::Normal,
            cfg.theme.on_surface_variant,
            alpha,
            cx,
            list_y,
            None,
            Some(list_h),
        );
        draw_text(
            cr,
            msg,
            "Inter",
            14.0,
            pango::Weight::Medium,
            cfg.theme.on_surface_variant,
            alpha,
            cx + 40.0,
            list_y + 10.0,
            Some(220.0),
            None,
        );
        draw_text(
            cr,
            sub,
            "Inter",
            11.5,
            pango::Weight::Normal,
            cfg.theme.outline,
            alpha,
            cx + 40.0,
            list_y + 30.0,
            Some(280.0),
            None,
        );
    } else {
        let end = (ui.scroll + visible_cap).min(ui.results.len());
        let has_scrollbar = ui.results.len() > visible_cap;
        let row_w = if has_scrollbar { list_w - 10.0 } else { list_w };

        for (vis_idx, real_idx) in (ui.scroll..end).enumerate() {
            let ry = list_y + vis_idx as f64 * (item_h + item_gap);
            let item_rect = Rect {
                x: list_x,
                y: ry,
                w: row_w,
                h: item_h,
            };
            layout_out.items.push((real_idx, item_rect));

            let is_selected = real_idx == ui.selected;
            let is_hovered = ui.hovered == Some(real_idx);
            if is_selected || is_hovered {
                rounded_rect(cr, item_rect.x, item_rect.y, item_rect.w, item_rect.h, 12.0, 12.0, 12.0, 12.0);
                let hi_alpha = if is_selected { 0.10 } else { 0.05 };
                set_rgba(cr, cfg.theme.on_surface, hi_alpha * alpha);
                let _ = cr.fill();
            }

            let item = &ui.results[real_idx];
            match item {
                ResultItem::App {
                    name,
                    sub,
                    icon_name,
                    is_fav,
                    ..
                } => {
                    let icon_size = 34;
                    let ix = item_rect.x + 10.0;
                    let iy = item_rect.y + (item_h - icon_size as f64) * 0.5;
                    if let Some(surf) = registry.get_icon_surface(icon_name, icon_size) {
                        cr.save().ok();
                        let sw = surf.width() as f64;
                        let sh = surf.height() as f64;
                        let ox = ix + (icon_size as f64 - sw) * 0.5;
                        let oy = iy + (icon_size as f64 - sh) * 0.5;
                        let _ = cr.set_source_surface(surf, ox, oy);
                        let _ = cr.paint_with_alpha(alpha);
                        cr.restore().ok();
                    } else {
                        draw_text(
                            cr,
                            "apps",
                            "Material Symbols Rounded",
                            24.0,
                            pango::Weight::Normal,
                            cfg.theme.on_surface_variant,
                            alpha,
                            ix + 4.0,
                            item_rect.y,
                            None,
                            Some(item_h),
                        );
                    }

                    let fav_w = if *is_fav { 28.0 } else { 0.0 };
                    let text_x = ix + icon_size as f64 + 12.0;
                    let text_max_w = (item_rect.w - (text_x - item_rect.x) - 16.0 - fav_w).max(60.0);

                    draw_text(
                        cr,
                        name,
                        "Inter",
                        13.5,
                        pango::Weight::Medium,
                        cfg.theme.on_surface,
                        alpha,
                        text_x,
                        item_rect.y + 8.0,
                        Some(text_max_w),
                        None,
                    );
                    draw_text(
                        cr,
                        sub,
                        "Inter",
                        11.0,
                        pango::Weight::Normal,
                        cfg.theme.outline,
                        alpha,
                        text_x,
                        item_rect.y + 27.0,
                        Some(text_max_w),
                        None,
                    );

                    if *is_fav {
                        draw_text(
                            cr,
                            "favorite",
                            "Material Symbols Rounded",
                            16.0,
                            pango::Weight::Normal,
                            cfg.theme.primary,
                            alpha,
                            item_rect.x + item_rect.w - 26.0,
                            item_rect.y,
                            None,
                            Some(item_h),
                        );
                    }
                }
                ResultItem::Action(action) => {
                    let ix = item_rect.x + 12.0;
                    draw_text(
                        cr,
                        &action.icon,
                        "Material Symbols Rounded",
                        24.0,
                        pango::Weight::Normal,
                        cfg.theme.on_surface_variant,
                        alpha,
                        ix,
                        item_rect.y,
                        None,
                        Some(item_h),
                    );
                    let text_x = ix + 36.0;
                    let text_max_w = (item_rect.w - (text_x - item_rect.x) - 12.0).max(60.0);
                    draw_text(
                        cr,
                        &action.name,
                        "Inter",
                        13.5,
                        pango::Weight::Medium,
                        cfg.theme.on_surface,
                        alpha,
                        text_x,
                        item_rect.y + 8.0,
                        Some(text_max_w),
                        None,
                    );
                    draw_text(
                        cr,
                        &action.desc,
                        "Inter",
                        11.0,
                        pango::Weight::Normal,
                        cfg.theme.outline,
                        alpha,
                        text_x,
                        item_rect.y + 27.0,
                        Some(text_max_w),
                        None,
                    );
                }
                ResultItem::Calc { expr, result } => {
                    let ix = item_rect.x + 12.0;
                    draw_text(
                        cr,
                        "function",
                        "Material Symbols Rounded",
                        24.0,
                        pango::Weight::Normal,
                        cfg.theme.on_surface_variant,
                        alpha,
                        ix,
                        item_rect.y,
                        None,
                        Some(item_h),
                    );

                    let has_expr = !expr.trim().is_empty();
                    let label = if !has_expr {
                        "Type an expression to calculate".to_string()
                    } else if ui.calc_pending {
                        "Calculating...".to_string()
                    } else if result.is_empty() {
                        "No result".to_string()
                    } else {
                        result.clone()
                    };
                    let color = if !has_expr {
                        cfg.theme.on_surface_variant
                    } else if label.starts_with("error:") || label.starts_with("warning:") {
                        cfg.theme.error
                    } else {
                        cfg.theme.on_surface
                    };

                    let text_x = ix + 36.0;
                    let badge_w = if !result.is_empty() && has_expr { 70.0 } else { 0.0 };
                    let text_max_w = (item_rect.w - (text_x - item_rect.x) - 14.0 - badge_w).max(60.0);
                    draw_text(
                        cr,
                        &label,
                        "Inter",
                        14.0,
                        pango::Weight::Medium,
                        color,
                        alpha,
                        text_x,
                        item_rect.y,
                        Some(text_max_w),
                        Some(item_h),
                    );

                    if !result.is_empty() && has_expr {
                        let bw = 64.0;
                        let bh = 26.0;
                        let bx = item_rect.x + item_rect.w - bw - 10.0;
                        let by = item_rect.y + (item_h - bh) * 0.5;
                        rounded_rect(cr, bx, by, bw, bh, 13.0, 13.0, 13.0, 13.0);
                        set_rgba(cr, cfg.theme.tertiary, alpha);
                        let _ = cr.fill();
                        draw_text(
                            cr,
                            "Copy",
                            "Inter",
                            11.5,
                            pango::Weight::Medium,
                            cfg.theme.on_tertiary,
                            alpha,
                            bx + 17.0,
                            by,
                            None,
                            Some(bh),
                        );
                    }
                }
                ResultItem::Wallpaper { name, path } => {
                    let tw = 56;
                    let th = 32;
                    let tx = item_rect.x + 10.0;
                    let ty = item_rect.y + (item_h - th as f64) * 0.5;

                    if !ui.wallpaper_thumbs.contains_key(path) {
                        if ui.wallpaper_thumbs.len() > 64 {
                            ui.wallpaper_thumbs.clear();
                        }
                        let thumb = decode_raster_to_surface(path, tw, th);
                        ui.wallpaper_thumbs.insert(path.clone(), thumb);
                    }
                    if let Some(Some(surf)) = ui.wallpaper_thumbs.get(path) {
                        cr.save().ok();
                        rounded_rect(cr, tx, ty, tw as f64, th as f64, 6.0, 6.0, 6.0, 6.0);
                        cr.clip();
                        let ox = tx + (tw as f64 - surf.width() as f64) * 0.5;
                        let oy = ty + (th as f64 - surf.height() as f64) * 0.5;
                        let _ = cr.set_source_surface(surf, ox, oy);
                        let _ = cr.paint_with_alpha(alpha);
                        cr.restore().ok();
                    } else {
                        draw_text(
                            cr,
                            "image",
                            "Material Symbols Rounded",
                            24.0,
                            pango::Weight::Normal,
                            cfg.theme.on_surface_variant,
                            alpha,
                            tx + 14.0,
                            item_rect.y,
                            None,
                            Some(item_h),
                        );
                    }

                    let text_x = tx + tw as f64 + 14.0;
                    let text_max_w = (item_rect.w - (text_x - item_rect.x) - 12.0).max(60.0);
                    draw_text(
                        cr,
                        name,
                        "Inter",
                        13.5,
                        pango::Weight::Medium,
                        cfg.theme.on_surface,
                        alpha,
                        text_x,
                        item_rect.y + 8.0,
                        Some(text_max_w),
                        None,
                    );
                    draw_text(
                        cr,
                        &path.to_string_lossy(),
                        "Inter",
                        10.5,
                        pango::Weight::Normal,
                        cfg.theme.outline,
                        alpha,
                        text_x,
                        item_rect.y + 27.0,
                        Some(text_max_w),
                        None,
                    );
                }
            }
        }

        // Scrollbar track/thumb
        if has_scrollbar {
            let track_x = list_x + list_w - 4.0;
            let total = ui.results.len() as f64;
            let vis = visible_cap as f64;
            let thumb_h = (list_h * (vis / total)).max(24.0);
            let max_scroll = (ui.results.len() - visible_cap) as f64;
            let frac = if max_scroll > 0.0 {
                ui.scroll as f64 / max_scroll
            } else {
                0.0
            };
            let thumb_y = list_y + (list_h - thumb_h) * frac;
            rounded_rect(cr, track_x, thumb_y, 3.0, thumb_h, 1.5, 1.5, 1.5, 1.5);
            set_rgba(cr, cfg.theme.outline, 0.45 * alpha);
            let _ = cr.fill();
        }
    }

    // SearchBar pill
    let sb_y = list_y + list_h + 12.0;
    let sb_rect = Rect {
        x: list_x,
        y: sb_y,
        w: list_w,
        h: search_h,
    };
    layout_out.search_bar = sb_rect;

    rounded_rect(cr, sb_rect.x, sb_rect.y, sb_rect.w, sb_rect.h, 22.0, 22.0, 22.0, 22.0);
    set_rgba(cr, cfg.theme.surface_container_high, 0.72 * alpha);
    let _ = cr.fill_preserve();
    cr.set_line_width(1.0);
    set_rgba(cr, cfg.theme.outline, 0.20 * alpha);
    let _ = cr.stroke();

    // Search icon
    draw_text(
        cr,
        "search",
        "Material Symbols Rounded",
        18.0,
        pango::Weight::Normal,
        cfg.theme.on_surface_variant,
        alpha,
        sb_rect.x + 16.0,
        sb_rect.y,
        None,
        Some(search_h),
    );

    let input_x = sb_rect.x + 44.0;
    let clear_reserve = if ui.query.is_empty() { 16.0 } else { 42.0 };
    let input_max_w = (sb_rect.w - 44.0 - clear_reserve).max(40.0);

    if ui.query.is_empty() {
        let ph = format!("Type \"{}\" for commands", cfg.action_prefix);
        draw_text(
            cr,
            &ph,
            "Inter",
            13.5,
            pango::Weight::Normal,
            cfg.theme.on_surface_variant,
            0.75 * alpha,
            input_x,
            sb_rect.y,
            Some(input_max_w),
            Some(search_h),
        );
        // Caret at start
        cr.rectangle(input_x, sb_rect.y + 13.0, 1.5, search_h - 26.0);
        set_rgba(cr, cfg.theme.primary, 0.9 * alpha);
        let _ = cr.fill();
    } else {
        let pango_layout = pangocairo::functions::create_layout(cr);
        let mut desc = FontDescription::from_string("Inter");
        desc.set_weight(pango::Weight::Normal);
        desc.set_absolute_size(13.5 * (pango::SCALE as f64));
        pango_layout.set_font_description(Some(&desc));
        pango_layout.set_text(&ui.query);

        let (tw, th) = pango_layout.pixel_size();
        let caret_pos = pango_layout.index_to_pos(ui.cursor.min(ui.query.len()) as i32);
        let caret_x_in_text = caret_pos.x() as f64 / pango::SCALE as f64;
        let scroll_x = if caret_x_in_text > input_max_w - 4.0 {
            caret_x_in_text - (input_max_w - 4.0)
        } else if (tw as f64) > input_max_w && caret_x_in_text < input_max_w * 0.25 {
            0.0
        } else {
            0.0
        };

        cr.save().ok();
        cr.rectangle(input_x, sb_rect.y, input_max_w, search_h);
        cr.clip();

        let text_y = sb_rect.y + (search_h - th as f64) * 0.5;
        cr.move_to(input_x - scroll_x, text_y);
        set_rgba(cr, cfg.theme.on_surface, alpha);
        pangocairo::functions::show_layout(cr, &pango_layout);

        let cx = (input_x - scroll_x + caret_x_in_text).clamp(input_x, input_x + input_max_w - 2.0);
        cr.rectangle(cx, sb_rect.y + 12.0, 1.5, search_h - 24.0);
        set_rgba(cr, cfg.theme.primary, 0.95 * alpha);
        let _ = cr.fill();
        cr.restore().ok();

        // Clear button
        let cbtn = Rect {
            x: sb_rect.x + sb_rect.w - 36.0,
            y: sb_rect.y + 6.0,
            w: 32.0,
            h: 32.0,
        };
        layout_out.clear_btn = cbtn;
        draw_text(
            cr,
            "close",
            "Material Symbols Rounded",
            17.0,
            pango::Weight::Normal,
            cfg.theme.on_surface_variant,
            alpha,
            cbtn.x + 7.0,
            cbtn.y,
            None,
            Some(cbtn.h),
        );
    }

    if ui.query.is_empty() {
        layout_out.clear_btn = Rect::default();
    }

    cr.restore().ok();
    (dmg_x, dmg_top, dmg_w, dmg_h)
}
