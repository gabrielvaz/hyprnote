//! Unlocked fork: timing curves for the floating chat's open and close transition. The
//! "Ask anything" pill grows into the panel (ease-out) and the panel shrinks back into the
//! pill (ease-in); the panel's content fades in after it grows and out before it shrinks.

use std::time::Duration;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Transition {
    Opening,
    Closing,
}

/// One frame of the transition: `grow` runs 0 (pill height) to 1 (panel height), `content`
/// is the panel content's opacity and `shell` the opacity of the panel's chrome.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub grow: f32,
    pub content: f32,
    pub shell: f32,
}

impl Transition {
    pub fn duration(self) -> Duration {
        match self {
            Self::Opening => Duration::from_millis(220),
            Self::Closing => Duration::from_millis(200),
        }
    }

    /// The frame `elapsed` into the transition, or `None` once it has finished.
    pub fn frame_at(self, elapsed: Duration) -> Option<Frame> {
        let total = self.duration();
        (elapsed < total).then(|| self.frame(elapsed.as_secs_f32() / total.as_secs_f32()))
    }

    /// The frame at progress `t` (0–1).
    pub fn frame(self, t: f32) -> Frame {
        let t = t.clamp(0., 1.);
        match self {
            Self::Opening => Frame {
                grow: ease_out_cubic(span(t, 0., 0.7)),
                content: ease_out_cubic(span(t, 0.45, 1.)),
                shell: 1.,
            },
            Self::Closing => Frame {
                grow: 1. - ease_in_cubic(span(t, 0.15, 0.9)),
                content: 1. - ease_in_cubic(span(t, 0., 0.35)),
                shell: 1. - span(t, 0.8, 1.),
            },
        }
    }
}

/// `t`'s progress through the sub-range `from..to`, clamped to 0–1.
pub fn span(t: f32, from: f32, to: f32) -> f32 {
    if to <= from {
        return if t >= to { 1. } else { 0. };
    }
    ((t - from) / (to - from)).clamp(0., 1.)
}

pub fn ease_out_cubic(t: f32) -> f32 {
    let inverse = 1. - t.clamp(0., 1.);
    1. - inverse * inverse * inverse
}

pub fn ease_in_cubic(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * t
}

pub fn lerp(from: f32, to: f32, t: f32) -> f32 {
    from + (to - from) * t
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    #[test]
    fn easing_curves_hit_their_endpoints_and_bend_the_right_way() {
        for ease in [ease_out_cubic, ease_in_cubic] {
            assert!(close(ease(0.), 0.));
            assert!(close(ease(1.), 1.));
            assert!(close(ease(-1.), 0.));
            assert!(close(ease(2.), 1.));
        }
        // Ease-out is ahead of linear at the midpoint, ease-in behind it.
        assert!(ease_out_cubic(0.5) > 0.5);
        assert!(ease_in_cubic(0.5) < 0.5);
    }

    #[test]
    fn span_maps_a_sub_range_and_clamps() {
        assert!(close(span(0.2, 0.4, 0.8), 0.));
        assert!(close(span(0.6, 0.4, 0.8), 0.5));
        assert!(close(span(0.9, 0.4, 0.8), 1.));
        assert!(close(span(0.5, 0.5, 0.5), 1.));
        assert!(close(lerp(50., 450., 0.25), 150.));
    }

    #[test]
    fn opening_grows_first_and_fades_content_in_after() {
        let start = Transition::Opening.frame(0.);
        assert_eq!(
            start,
            Frame {
                grow: 0.,
                content: 0.,
                shell: 1.
            }
        );
        let early = Transition::Opening.frame(0.3);
        assert!(early.grow > 0.5 && close(early.content, 0.));
        let end = Transition::Opening.frame(1.);
        assert!(close(end.grow, 1.) && close(end.content, 1.) && close(end.shell, 1.));
    }

    #[test]
    fn closing_fades_content_out_before_shrinking() {
        let start = Transition::Closing.frame(0.);
        assert_eq!(
            start,
            Frame {
                grow: 1.,
                content: 1.,
                shell: 1.
            }
        );
        let early = Transition::Closing.frame(0.15);
        assert!(close(early.grow, 1.) && early.content < 1.);
        let mid = Transition::Closing.frame(0.4);
        assert!(close(mid.content, 0.) && mid.grow < 1. && close(mid.shell, 1.));
        let end = Transition::Closing.frame(1.);
        assert!(close(end.grow, 0.) && close(end.content, 0.) && close(end.shell, 0.));
    }

    #[test]
    fn frames_stop_once_the_duration_has_passed() {
        let total = Transition::Closing.duration();
        assert!(Transition::Closing.frame_at(Duration::ZERO).is_some());
        assert!(Transition::Closing.frame_at(total).is_none());
        assert!(
            Transition::Opening.duration() >= Duration::from_millis(180)
                && Transition::Opening.duration() <= Duration::from_millis(250)
        );
    }
}
