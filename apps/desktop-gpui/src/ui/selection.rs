//! Mouse text selection across read-only text elements, the browser behaviour GPUI's
//! `StyledText` lacks. Each selectable element records its layout as it paints, in document
//! order; a drag then spans elements and the selected text comes back element by element.

use std::{cell::RefCell, ops::Range, rc::Rc};

use gpui::{
    AnyElement, IntoElement, ParentElement, Pixels, Point, SharedString, Styled, TextLayout,
    Window, canvas, div, fill, point, px, size,
};

/// A point in the selectable text: an element's key and a byte in its text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Caret {
    pub key: SharedString,
    pub byte: usize,
}

/// A text element as last painted, in document order.
#[derive(Clone)]
pub struct Painted {
    pub key: SharedString,
    pub text: SharedString,
    pub layout: TextLayout,
}

/// The webview's text selection colour as shipping renders it.
const SELECTION: u32 = 0xafd3fa;

/// The caret under `position`; with `nearest`, a point between or beside elements snaps to the
/// vertically closest one, so a drag past the text keeps extending the selection.
pub fn caret_at(texts: &[Painted], position: Point<Pixels>, nearest: bool) -> Option<Caret> {
    let inside = texts
        .iter()
        .find(|painted| painted.layout.bounds().contains(&position));
    let painted = inside.or_else(|| {
        nearest
            .then(|| {
                texts.iter().min_by(|a, b| {
                    let distance = |painted: &Painted| {
                        let bounds = painted.layout.bounds();
                        let y = f32::from(position.y);
                        if y < f32::from(bounds.top()) {
                            f32::from(bounds.top()) - y
                        } else {
                            (y - f32::from(bounds.bottom())).max(0.)
                        }
                    };
                    distance(a).total_cmp(&distance(b))
                })
            })
            .flatten()
    })?;
    let byte = painted
        .layout
        .index_for_position(position)
        .unwrap_or_else(|byte| byte);
    Some(Caret {
        key: painted.key.clone(),
        byte,
    })
}

/// Each selected element's index in `texts` and its selected byte range, in document order.
pub fn selected_ranges(
    texts: &[(SharedString, usize)],
    (anchor, head): &(Caret, Caret),
) -> Vec<(usize, Range<usize>)> {
    let index = |caret: &Caret| texts.iter().position(|(key, _)| *key == caret.key);
    let (Some(a), Some(b)) = (index(anchor), index(head)) else {
        return Vec::new();
    };
    let ((start, from), (end, to)) = if (a, anchor.byte) <= (b, head.byte) {
        ((a, anchor.byte), (b, head.byte))
    } else {
        ((b, head.byte), (a, anchor.byte))
    };
    (start..=end)
        .map(|index| {
            let len = texts[index].1;
            let first = if index == start { from.min(len) } else { 0 };
            let last = if index == end { to.min(len) } else { len };
            (index, first..last.max(first))
        })
        .collect()
}

/// A drag selection over the selectable elements one view paints.
#[derive(Default)]
pub struct TextSelection {
    pub selection: Option<(Caret, Caret)>,
    pub selecting: bool,
    pub texts: Rc<RefCell<Vec<Painted>>>,
}

impl TextSelection {
    /// Starts a selection at a pressed point; false when it is not over selectable text.
    pub fn press(&mut self, position: Point<Pixels>) -> bool {
        let caret = caret_at(&self.texts.borrow(), position, false);
        self.selecting = caret.is_some();
        self.selection = caret.map(|caret| (caret.clone(), caret));
        self.selecting
    }

    /// Moves the selection's head; true when the selection changed.
    pub fn drag(&mut self, position: Point<Pixels>) -> bool {
        if !self.selecting {
            return false;
        }
        let Some(head) = caret_at(&self.texts.borrow(), position, true) else {
            return false;
        };
        match &mut self.selection {
            Some((_, current)) if *current != head => {
                *current = head;
                true
            }
            _ => false,
        }
    }

    pub fn clear(&mut self) -> bool {
        self.selecting = false;
        self.selection.take().is_some()
    }

    /// True once the selection covers at least one character.
    pub fn is_empty(&self) -> bool {
        self.selection
            .as_ref()
            .is_none_or(|(anchor, head)| anchor == head)
    }

    /// The selected slice of each painted element, keyed, in document order.
    pub fn selected(&self) -> Vec<(SharedString, String)> {
        let Some(selection) = &self.selection else {
            return Vec::new();
        };
        let texts = self.texts.borrow();
        let keys: Vec<(SharedString, usize)> = texts
            .iter()
            .map(|painted| (painted.key.clone(), painted.text.len()))
            .collect();
        selected_ranges(&keys, selection)
            .into_iter()
            .filter_map(|(index, range)| {
                let painted = &texts[index];
                let text = painted.text.get(range)?;
                Some((painted.key.clone(), text.to_owned()))
            })
            .collect()
    }

    /// Wraps a text element so it records its layout for this selection and paints its share
    /// of the selection behind its glyphs.
    pub fn selectable(
        &self,
        key: impl Into<SharedString>,
        text: impl Into<SharedString>,
        layout: TextLayout,
        element: impl IntoElement,
    ) -> AnyElement {
        let key = key.into();
        let text = text.into();
        let texts = self.texts.clone();
        let selection = self.selection.clone();
        div()
            .relative()
            .child(
                canvas(
                    |_, _, _| (),
                    move |_, (), window, _| {
                        let mut texts = texts.borrow_mut();
                        paint_selection(&texts, &key, &layout, selection.as_ref(), window);
                        texts.push(Painted {
                            key: key.clone(),
                            text: text.clone(),
                            layout: layout.clone(),
                        });
                    },
                )
                .absolute()
                .inset_0(),
            )
            .child(element)
            .into_any_element()
    }
}

/// Paints this element's share of the selection; elements painted earlier come first.
pub fn paint_selection(
    earlier: &[Painted],
    key: &SharedString,
    layout: &TextLayout,
    selection: Option<&(Caret, Caret)>,
    window: &mut Window,
) {
    let Some((anchor, head)) = selection else {
        return;
    };
    let seen = |caret: &Caret| earlier.iter().any(|painted| painted.key == caret.key);
    let len = layout.len();
    let range = match (anchor.key == *key, head.key == *key) {
        (true, true) => anchor.byte.min(head.byte)..anchor.byte.max(head.byte),
        (true, false) if seen(head) => 0..anchor.byte,
        (true, false) => anchor.byte..len,
        (false, true) if seen(anchor) => 0..head.byte,
        (false, true) => head.byte..len,
        (false, false) if seen(anchor) != seen(head) => 0..len,
        _ => return,
    };
    if range.is_empty() {
        return;
    }
    let (Some(a), Some(b)) = (
        layout.position_for_index(range.start),
        layout.position_for_index(range.end.min(len)),
    ) else {
        return;
    };
    let height = layout.line_height();
    let bounds = layout.bounds();
    let mut y = a.y;
    while y <= b.y {
        let left = if y == a.y { a.x } else { bounds.left() };
        let right = if y == b.y { b.x } else { bounds.right() };
        window.paint_quad(fill(
            gpui::Bounds::new(point(left, y), size((right - left).max(px(1.)), height)),
            gpui::rgb(SELECTION),
        ));
        y += height;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_selection_spans_elements_in_document_order_whichever_way_it_was_dragged() {
        let texts: Vec<(SharedString, usize)> =
            vec![("a".into(), 5), ("b".into(), 3), ("c".into(), 4)];
        let caret = |key: &str, byte| Caret {
            key: key.to_owned().into(),
            byte,
        };
        let expected = vec![(0, 2..5), (1, 0..3), (2, 0..1)];
        assert_eq!(
            selected_ranges(&texts, &(caret("a", 2), caret("c", 1))),
            expected
        );
        assert_eq!(
            selected_ranges(&texts, &(caret("c", 1), caret("a", 2))),
            expected
        );
        assert_eq!(
            selected_ranges(&texts, &(caret("b", 2), caret("b", 0))),
            vec![(1, 0..2)]
        );
        assert!(selected_ranges(&texts, &(caret("gone", 0), caret("a", 1))).is_empty());
    }
}
