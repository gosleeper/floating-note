use crate::storage::{Config, ScreenPosition};
use serde::Serialize;
use tauri::{LogicalSize, Monitor, PhysicalPosition, PhysicalSize, WebviewWindow};

const MIN_VISIBLE_LOGICAL_PX: f64 = 40.0;

#[derive(Clone, Copy, Serialize)]
pub struct NoteSize {
    pub width: u32,
    pub height: u32,
}

pub fn fit(window: &WebviewWindow, width: i32, height: u32) -> tauri::Result<NoteSize> {
    let monitor = window.current_monitor()?.or(window.primary_monitor()?);
    let size = if let Some(monitor) = &monitor {
        let scale = monitor.scale_factor();
        let work = monitor.work_area().size.to_logical::<u32>(scale);
        NoteSize {
            width: (width as u32).min(work.width.max(1)),
            height: height.clamp(1, (work.height * 4 / 5).max(1)),
        }
    } else {
        NoteSize {
            width: width as u32,
            height: height.clamp(1, 640),
        }
    };
    let target = LogicalSize::new(size.width, size.height);
    if window.inner_size()? != target.to_physical::<u32>(window.scale_factor()?) {
        window.set_size(target)?;
    }
    if let Some(monitor) = &monitor {
        let position = window.outer_position()?;
        keep_reachable(window, monitor, position)?;
    }
    Ok(size)
}

fn clamp_reachable(
    desired: PhysicalPosition<i32>,
    window_size: PhysicalSize<u32>,
    work_origin: PhysicalPosition<i32>,
    work_size: PhysicalSize<u32>,
    min_visible: u32,
) -> PhysicalPosition<i32> {
    let vis_w = min_visible
        .min(window_size.width.max(1))
        .min(work_size.width.max(1)) as i32;
    let vis_h = min_visible
        .min(window_size.height.max(1))
        .min(work_size.height.max(1)) as i32;
    let min_x = work_origin.x - window_size.width as i32 + vis_w;
    let max_x = work_origin.x + work_size.width as i32 - vis_w;
    let min_y = work_origin.y - window_size.height as i32 + vis_h;
    let max_y = work_origin.y + work_size.height as i32 - vis_h;
    PhysicalPosition::new(
        desired.x.clamp(min_x, max_x.max(min_x)),
        desired.y.clamp(min_y, max_y.max(min_y)),
    )
}

fn has_visible_overlap(
    point: PhysicalPosition<i32>,
    window_size: PhysicalSize<u32>,
    work_origin: PhysicalPosition<i32>,
    work_size: PhysicalSize<u32>,
    min_visible: u32,
) -> bool {
    let min_vis = i64::from(min_visible.min(window_size.width.max(1)).min(work_size.width.max(1)));
    let min_vis_h = i64::from(min_visible.min(window_size.height.max(1)).min(work_size.height.max(1)));
    let ox1 = i64::from(point.x).max(i64::from(work_origin.x));
    let oy1 = i64::from(point.y).max(i64::from(work_origin.y));
    let ox2 = (i64::from(point.x) + i64::from(window_size.width))
        .min(i64::from(work_origin.x) + i64::from(work_size.width));
    let oy2 = (i64::from(point.y) + i64::from(window_size.height))
        .min(i64::from(work_origin.y) + i64::from(work_size.height));
    (ox2 - ox1) >= min_vis && (oy2 - oy1) >= min_vis_h
}

fn keep_reachable(
    window: &WebviewWindow,
    monitor: &Monitor,
    desired: PhysicalPosition<i32>,
) -> tauri::Result<()> {
    let work = monitor.work_area();
    let window_size = window.outer_size()?;
    let min_visible = (MIN_VISIBLE_LOGICAL_PX * monitor.scale_factor()).round().max(1.0) as u32;
    let position = clamp_reachable(desired, window_size, work.position, work.size, min_visible);
    if window.outer_position()? != position {
        window.set_position(position)?;
    }
    Ok(())
}

fn move_inside(
    window: &WebviewWindow,
    monitor: &Monitor,
    desired: PhysicalPosition<i32>,
) -> tauri::Result<()> {
    let work = monitor.work_area();
    let window_size = window.outer_size()?;
    let max_x = work.position.x + work.size.width.saturating_sub(window_size.width) as i32;
    let max_y = work.position.y + work.size.height.saturating_sub(window_size.height) as i32;
    let position = PhysicalPosition::new(
        desired.x.clamp(work.position.x, max_x),
        desired.y.clamp(work.position.y, max_y),
    );
    if window.outer_position()? != position {
        window.set_position(position)?;
    }
    Ok(())
}

pub fn capture(window: &WebviewWindow) -> tauri::Result<Option<ScreenPosition>> {
    let Some(monitor) = window.current_monitor()? else {
        return Ok(None);
    };
    let origin = monitor.work_area().position;
    let actual = window.outer_position()?;
    let relative = PhysicalPosition::new(actual.x - origin.x, actual.y - origin.y)
        .to_logical::<i32>(monitor.scale_factor());
    Ok(Some(ScreenPosition {
        name: monitor.name().cloned(),
        origin_x: origin.x,
        origin_y: origin.y,
        x: relative.x,
        y: relative.y,
    }))
}

pub fn restore(window: &WebviewWindow, config: &Config, reset: bool) -> tauri::Result<()> {
    let monitors = window.available_monitors()?;
    let mut target = None;
    if !reset {
        if let Some(saved) = &config.position {
            let exact = monitors.iter().find(|monitor| {
                let origin = monitor.work_area().position;
                monitor.name() == saved.name.as_ref()
                    && (origin.x, origin.y) == (saved.origin_x, saved.origin_y)
            });
            let by_name = || {
                let name = saved.name.as_ref()?;
                let mut named = monitors
                    .iter()
                    .filter(|monitor| monitor.name() == Some(name));
                let monitor = named.next()?;
                named.next().is_none().then_some(monitor)
            };
            if let Some(monitor) = exact.or_else(by_name) {
                let origin = monitor.work_area().position;
                let scale = monitor.scale_factor();
                let x = (f64::from(saved.x) * scale) as i32;
                let y = (f64::from(saved.y) * scale) as i32;
                target = Some((
                    monitor,
                    PhysicalPosition::new(origin.x.saturating_add(x), origin.y.saturating_add(y)),
                ));
            }
        } else if let Some((x, y)) = config.x.zip(config.y) {
            // FloatNote 0.2 stored desktop coordinates in logical pixels.
            target = monitors.iter().find_map(|monitor| {
                let scale = monitor.scale_factor();
                let work = monitor.work_area();
                let point = PhysicalPosition::new(
                    (f64::from(x) * scale) as i32,
                    (f64::from(y) * scale) as i32,
                );
                in_work_area(point, work.position, work.size.width, work.size.height)
                    .then_some((monitor, point))
            });
        }
    }
    if let Some((monitor, point)) = target {
        return keep_reachable(window, monitor, point);
    }

    let monitor = if reset {
        window.current_monitor()?.or(window.primary_monitor()?)
    } else {
        window.primary_monitor()?.or(window.current_monitor()?)
    };
    if let Some(monitor) = monitor {
        let work = monitor.work_area();
        let window_width = window.outer_size()?.width;
        let scale = monitor.scale_factor();
        let point = PhysicalPosition::new(
            work.position.x + work.size.width.saturating_sub(window_width) as i32
                - (60.0 * scale) as i32,
            work.position.y + (100.0 * scale) as i32,
        );
        move_inside(window, &monitor, point)?;
    }
    Ok(())
}

fn in_work_area(
    point: PhysicalPosition<i32>,
    origin: PhysicalPosition<i32>,
    width: u32,
    height: u32,
) -> bool {
    (0..i64::from(width)).contains(&(i64::from(point.x) - i64::from(origin.x)))
        && (0..i64::from(height)).contains(&(i64::from(point.y) - i64::from(origin.y)))
}

pub fn recover_if_offscreen(window: &WebviewWindow, config: &Config) -> tauri::Result<()> {
    let point = window.outer_position()?;
    let window_size = window.outer_size()?;
    if !window.available_monitors()?.iter().any(|monitor| {
        let work = monitor.work_area();
        let min_visible = (MIN_VISIBLE_LOGICAL_PX * monitor.scale_factor()).round().max(1.0) as u32;
        has_visible_overlap(point, window_size, work.position, work.size, min_visible)
    }) {
        restore(window, config, true)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_reachable_allows_dragging_mostly_offscreen_on_all_edges() {
        let work_pos = PhysicalPosition::new(0, 0);
        let work_size = PhysicalSize::new(1920, 1080);
        let win_size = PhysicalSize::new(360, 240);

        // Dragged mostly off left & top edges -> keeps 40px strip visible
        assert_eq!(
            clamp_reachable(PhysicalPosition::new(-500, -400), win_size, work_pos, work_size, 40),
            PhysicalPosition::new(-320, -200)
        );
        // Dragged mostly off right & bottom edges -> keeps 40px strip visible
        assert_eq!(
            clamp_reachable(PhysicalPosition::new(2200, 1300), win_size, work_pos, work_size, 40),
            PhysicalPosition::new(1880, 1040)
        );
        // Partially offscreen within limit -> preserved untouched
        assert_eq!(
            clamp_reachable(PhysicalPosition::new(1720, 920), win_size, work_pos, work_size, 40),
            PhysicalPosition::new(1720, 920)
        );
    }

    #[test]
    fn visible_overlap_accepts_edge_docked_and_rejects_disconnected_monitor() {
        let work_pos = PhysicalPosition::new(0, 0);
        let work_size = PhysicalSize::new(1920, 1080);
        let win_size = PhysicalSize::new(360, 240);

        // Half hidden on top-left and bottom-right still has >=40px overlap
        assert!(has_visible_overlap(
            PhysicalPosition::new(-300, -180),
            win_size,
            work_pos,
            work_size,
            40
        ));
        assert!(has_visible_overlap(
            PhysicalPosition::new(1880, 1040),
            win_size,
            work_pos,
            work_size,
            40
        ));
        // Completely offscreen (e.g. disconnected external monitor)
        assert!(!has_visible_overlap(
            PhysicalPosition::new(2560, 100),
            win_size,
            work_pos,
            work_size,
            40
        ));
    }
}
