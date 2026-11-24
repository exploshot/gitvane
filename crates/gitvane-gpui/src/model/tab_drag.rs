pub const TAB_DRAG_THRESHOLD_PX: f32 = 4.0;
const MIDPOINT_DIVISOR: f32 = 2.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TabRect<K> {
    pub key: K,
    pub left: f32,
    pub width: f32,
}

fn has_crossed_drag_threshold(dx: f32, dy: f32) -> bool {
    dx.abs() >= TAB_DRAG_THRESHOLD_PX || dy.abs() >= TAB_DRAG_THRESHOLD_PX
}

fn index_for_pointer_x<K: PartialEq>(
    rects: &[TabRect<K>],
    dragged: &K,
    pointer_center_x: f32,
) -> usize {
    rects
        .iter()
        .filter(|rect| rect.key != *dragged)
        .filter(|rect| rect.left + rect.width / MIDPOINT_DIVISOR < pointer_center_x)
        .count()
}

fn reorder_tab_ids<K: Clone + PartialEq>(order: &[K], id: &K, to_index: usize) -> Vec<K> {
    let Some(from) = order.iter().position(|candidate| candidate == id) else {
        return order.to_vec();
    };
    let target = to_index.min(order.len() - 1);
    if target == from {
        return order.to_vec();
    }
    let mut next = order.to_vec();
    let moved = next.remove(from);
    next.insert(target, moved);
    next
}

#[derive(Debug, Clone)]
pub struct TabDrag<K> {
    id: K,
    origin: (f32, f32),
    rects: Vec<TabRect<K>>,
    origin_order: Vec<K>,
    gap: f32,
    active: bool,
    cancelled: bool,
    offset_x: f32,
    order: Vec<K>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TabDrop<K> {
    pub id: K,
    pub to_index: usize,
}

impl<K: Clone + PartialEq> TabDrag<K> {
    pub fn begin(id: K, x: f32, y: f32, rects: Vec<TabRect<K>>, gap: f32) -> Self {
        let origin_order: Vec<K> = rects.iter().map(|rect| rect.key.clone()).collect();
        Self {
            id,
            origin: (x, y),
            rects,
            order: origin_order.clone(),
            origin_order,
            gap,
            active: false,
            cancelled: false,
            offset_x: 0.0,
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn owns_pointer(&self) -> bool {
        self.active || self.cancelled
    }

    pub fn cancel(&mut self) {
        self.cancelled = true;
        self.active = false;
        self.offset_x = 0.0;
        self.order = self.origin_order.clone();
    }

    fn dragged_rect(&self) -> Option<&TabRect<K>> {
        self.rects.iter().find(|rect| rect.key == self.id)
    }

    pub fn pointer_moved(&mut self, x: f32, y: f32) {
        if self.cancelled {
            return;
        }
        let dx = x - self.origin.0;
        if !self.active {
            if !has_crossed_drag_threshold(dx, y - self.origin.1) {
                return;
            }
            self.active = true;
        }
        let (Some(dragged), Some(first), Some(last)) =
            (self.dragged_rect(), self.rects.first(), self.rects.last())
        else {
            return;
        };
        let min_offset = first.left - dragged.left;
        let max_offset = last.left + last.width - dragged.width - dragged.left;
        let offset_x = dx.clamp(min_offset, max_offset.max(min_offset));
        let center = dragged.left + dx + dragged.width / MIDPOINT_DIVISOR;
        let target = index_for_pointer_x(&self.rects, &self.id, center);
        let order = reorder_tab_ids(&self.origin_order, &self.id, target);
        self.offset_x = offset_x;
        self.order = order;
    }

    pub fn displacement_for(&self, key: &K) -> f32 {
        if !self.active || self.cancelled {
            return 0.0;
        }
        if *key == self.id {
            return self.offset_x;
        }
        let (Some(original), Some(first)) =
            (self.rects.iter().find(|rect| rect.key == *key), self.rects.first())
        else {
            return 0.0;
        };
        let mut left = first.left;
        for candidate in &self.order {
            if candidate == key {
                return left - original.left;
            }
            let Some(rect) = self.rects.iter().find(|rect| rect.key == *candidate) else {
                return 0.0;
            };
            left += rect.width + self.gap;
        }
        0.0
    }

    pub fn finish(self) -> Option<TabDrop<K>> {
        if !self.active || self.cancelled {
            return None;
        }
        let to_index = self.order.iter().position(|candidate| candidate == &self.id)?;
        Some(TabDrop { id: self.id, to_index })
    }
}
