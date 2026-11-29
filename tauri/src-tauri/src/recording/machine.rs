//! When a game is recorded: Idle -> WaitingForWindow -> Recording ->
//! Finalizing -> Idle, driven by the client's phase and the game window.
//! Pure; the service performs the actions it returns.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Idle,
    /// The client says a game is on; the game's window isn't open yet
    WaitingForWindow {
        game_id: i64,
    },
    Recording {
        game_id: i64,
    },
    /// Capture stopped; the files are being written
    Finalizing {
        game_id: i64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    /// The client's phase is InProgress or Reconnect
    InGame {
        game_id: Option<i64>,
    },
    /// The client is up and the phase is anything else: WaitingForStats,
    /// EndOfGame, the lobby, champion select
    OutOfGame,
    /// The client went away. The game itself may still be running.
    ClientGone,
    WindowFound,
    WindowClosed,
    CaptureFailed,
    Finalized,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Look for the game window about once a second
    WatchForWindow,
    StartCapture {
        game_id: i64,
    },
    /// Stop capturing and write the game's files
    Finalize {
        game_id: i64,
    },
}

/// The next state, and what to do on the way there. `enabled` is the
/// Settings switch, read when a game starts; a game already being recorded
/// finishes whatever the switch says now.
pub fn step(state: State, input: Input, enabled: bool) -> (State, Option<Action>) {
    use Input::*;
    use State::*;
    match (state, input) {
        (
            Idle,
            InGame {
                game_id: Some(game_id),
            },
        ) if enabled => (WaitingForWindow { game_id }, Some(Action::WatchForWindow)),
        (WaitingForWindow { game_id }, WindowFound) => (
            Recording { game_id },
            Some(Action::StartCapture { game_id }),
        ),
        // The game ended, or the client left, before its window ever opened
        (WaitingForWindow { .. }, OutOfGame | ClientGone) => (Idle, None),
        (Recording { game_id }, OutOfGame | WindowClosed | CaptureFailed) => {
            (Finalizing { game_id }, Some(Action::Finalize { game_id }))
        }
        (Finalizing { .. }, Finalized) => (Idle, None),
        // Everything else changes nothing: a client that drops mid-game leaves
        // the recording running until the window closes, and a second
        // InGame for the same game (Reconnect) is the same game
        (state, _) => (state, None),
    }
}

#[cfg(test)]
mod tests {
    use super::Input::*;
    use super::State::*;
    use super::*;

    fn run(inputs: &[Input], enabled: bool) -> (State, Vec<Action>) {
        let mut state = Idle;
        let mut actions = Vec::new();
        for input in inputs {
            let (next, action) = step(state, *input, enabled);
            state = next;
            actions.extend(action);
        }
        (state, actions)
    }

    const GAME: Input = InGame { game_id: Some(7) };

    #[test]
    fn a_game_is_recorded_from_its_window_to_its_end() {
        let (state, actions) = run(&[OutOfGame, GAME, WindowFound, OutOfGame, Finalized], true);
        assert_eq!(state, Idle);
        assert_eq!(
            actions,
            [
                Action::WatchForWindow,
                Action::StartCapture { game_id: 7 },
                Action::Finalize { game_id: 7 },
            ]
        );
    }

    #[test]
    fn nothing_starts_out_of_a_game_or_with_recording_off() {
        // Champion select and the lobby are OutOfGame
        assert_eq!(
            run(&[OutOfGame, WindowFound, OutOfGame], true),
            (Idle, vec![])
        );
        assert_eq!(run(&[GAME, WindowFound], false), (Idle, vec![]));
        // A game without an id can't be tied to its match
        assert_eq!(
            run(&[InGame { game_id: None }, WindowFound], true),
            (Idle, vec![])
        );
    }

    #[test]
    fn a_game_that_ends_before_its_window_opens_records_nothing() {
        let (state, actions) = run(&[GAME, OutOfGame, WindowFound], true);
        assert_eq!(state, Idle);
        assert_eq!(actions, [Action::WatchForWindow]);
    }

    #[test]
    fn the_window_closing_or_capture_failing_finalizes() {
        for end in [WindowClosed, CaptureFailed] {
            let (state, actions) = run(&[GAME, WindowFound, end], true);
            assert_eq!(state, Finalizing { game_id: 7 });
            assert_eq!(actions.last(), Some(&Action::Finalize { game_id: 7 }));
        }
    }

    #[test]
    fn the_client_dropping_mid_game_keeps_recording_until_the_window_closes() {
        let (state, _) = run(&[GAME, WindowFound, ClientGone, GAME], true);
        assert_eq!(state, Recording { game_id: 7 });
        let (state, actions) = run(&[GAME, WindowFound, ClientGone, WindowClosed], true);
        assert_eq!(state, Finalizing { game_id: 7 });
        assert_eq!(actions.len(), 3);
    }

    #[test]
    fn turning_recording_off_mid_game_still_finishes_the_game() {
        let mut state = Recording { game_id: 7 };
        let (next, action) = step(state, OutOfGame, false);
        state = next;
        assert_eq!(state, Finalizing { game_id: 7 });
        assert_eq!(action, Some(Action::Finalize { game_id: 7 }));
    }

    #[test]
    fn a_new_game_waits_for_the_last_one_to_finish_writing() {
        let (state, actions) = run(
            &[GAME, WindowFound, OutOfGame, InGame { game_id: Some(8) }],
            true,
        );
        assert_eq!(state, Finalizing { game_id: 7 });
        assert_eq!(actions.len(), 3);
    }
}
