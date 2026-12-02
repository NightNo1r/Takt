use std::mem;

// Modifier events carry no typed text. The activity counter changes on ordinary keys and clicks.
#[derive(Default)]
pub(super) enum CommandTaps {
    #[default]
    Idle,
    Down {
        at: f64,
        activity: u32,
        second: bool,
    },
    FirstTap {
        at: f64,
        activity: u32,
    },
    Overlapping,
}

pub(super) enum Edge {
    Press,
    Release,
    Cancel,
}

impl CommandTaps {
    pub(super) fn observe(&mut self, edge: Edge, at: f64, activity: u32) -> bool {
        const TAP_SECONDS: f64 = 0.35;
        let recent = |previous| (0.0..=TAP_SECONDS).contains(&(at - previous));
        *self = match (mem::take(self), edge) {
            (Self::Overlapping | Self::Down { .. }, Edge::Press) => Self::Overlapping,
            (previous, Edge::Press) => {
                let second = matches!(previous, Self::FirstTap { at, activity: count } if recent(at) && count == activity);
                Self::Down {
                    at,
                    activity,
                    second,
                }
            }
            (
                Self::Down {
                    at: start,
                    activity: count,
                    second,
                },
                Edge::Release,
            ) if recent(start) && count == activity => {
                if second {
                    return true;
                }
                Self::FirstTap { at, activity }
            }
            _ => Self::Idle,
        };
        false
    }
}

#[cfg(test)]
mod tests {
    use super::{CommandTaps, Edge::*};

    #[test]
    fn only_two_clean_taps_open_quick_add() {
        let run = |events: Vec<_>| {
            let mut taps = CommandTaps::default();
            events
                .into_iter()
                .filter_map(|(edge, time, count)| taps.observe(edge, time, count).then_some(time))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            run(vec![
                (Press, 0., 0),
                (Release, 0.06, 0),
                (Press, 0.18, 0),
                (Release, 0.25, 0),
                (Press, 0.3, 0),
                (Release, 0.35, 0)
            ]),
            vec![0.25]
        );
        for events in [
            vec![
                (Press, 0., 0),
                (Release, 0.1, 1),
                (Press, 0.2, 1),
                (Release, 0.3, 1),
            ], // Command+C
            vec![
                (Press, 0., 0),
                (Release, 0.1, 0),
                (Press, 0.2, 0),
                (Release, 0.3, 1),
            ], // second chord
            vec![
                (Press, 0., 0),
                (Release, 0.1, 0),
                (Press, 0.2, 1),
                (Release, 0.3, 1),
            ], // intervening click
            vec![
                (Press, 0., 0),
                (Release, 0.1, 0),
                (Cancel, 0.12, 0),
                (Press, 0.2, 0),
                (Release, 0.3, 0),
            ],
            vec![
                (Press, 0., 0),
                (Release, 0.1, 0),
                (Press, 0.6, 0),
                (Release, 0.7, 0),
            ],
            vec![
                (Press, 0., 0),
                (Release, 0.1, 0),
                (Press, 0.2, 0),
                (Release, 0.8, 0),
            ],
            vec![
                (Press, 0., 0),
                (Press, 0.02, 0),
                (Press, 0.03, 0),
                (Release, 0.1, 0),
                (Press, 0.2, 0),
                (Release, 0.3, 0),
            ],
        ] {
            assert!(run(events).is_empty());
        }
    }
}
