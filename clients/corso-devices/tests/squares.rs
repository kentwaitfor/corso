use corso_devices::Squares;

/// What the daemon draws for links that were made up for its own test.
const DRAWN: &str = include_str!("../../../crates/corso-server/src/pairing/original.json");

fn codes() -> Vec<String> {
    let all: serde_json::Value = serde_json::from_str(DRAWN).unwrap();
    let all = all.as_array().unwrap().iter();
    all.map(|one| one["qr"].as_str().unwrap().to_owned())
        .collect()
}

/// Whether the square is dark.
fn is_dark(squares: &Squares, row: usize, column: usize) -> bool {
    let mut lines = squares.lines();
    lines.any(|(at, first, length)| at == row && (first..first + length).contains(&column))
}

#[test]
fn every_code_of_the_daemon_can_be_read() {
    let codes = codes();
    assert_eq!(codes.len(), 6);
    for code in codes {
        let squares = Squares::read(&code).unwrap();
        // Four light squares on each side.
        let letters = code.lines().next().unwrap().chars();
        let blanks = letters.filter(|letter| " █▀▄".contains(*letter)).count();
        assert_eq!(squares.width() + 8, blanks);
        // The three corners by which a scanner finds the code.
        let end = squares.width() - 7;
        for (row, column) in [(0, 0), (0, end), (end, 0)] {
            for at in 0..7 {
                assert!(is_dark(&squares, row, column + at));
                assert!(is_dark(&squares, row + 6, column + at));
                assert!(is_dark(&squares, row + at, column));
                assert!(is_dark(&squares, row + at, column + 6));
                assert!(at % 6 == 0 || !is_dark(&squares, row + 1, column + at.clamp(1, 5)));
            }
            assert!(is_dark(&squares, row + 3, column + 3));
        }
        // The dotted lines between them.
        for at in 8..end {
            assert_eq!(is_dark(&squares, 6, at), at % 2 == 0);
            assert_eq!(is_dark(&squares, at, 6), at % 2 == 0);
        }
    }
}

#[test]
fn anything_else_is_no_code() {
    assert_eq!(Squares::read(""), None);
    assert_eq!(Squares::read("    \n    "), None);
    assert_eq!(Squares::read("https://example.com"), None);
    assert_eq!(Squares::read("██\n██"), None);
    let code = codes().remove(0);
    let cut: Vec<_> = code.lines().take(12).collect();
    assert_eq!(Squares::read(&cut.join("\n")), None);
}

#[test]
fn it_does_not_show_what_it_holds() {
    let squares = Squares::read(&codes()[0]).unwrap();
    let shown = format!("{squares:?}");
    assert!(shown.contains("hidden") && shown.len() < 30, "{shown}");
}
