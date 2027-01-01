//! Notices a change of the messages, because a compiler cannot know which browsers people have.

/// What [`SPEAKS`](crate::SPEAKS) stood at, and the sum of the messages then.
const LAST: (u32, u64) = (1, 3_710_550_171_244_748_234);

/// The code without comments and spaces. Any change of it counts, because few of them leave the messages as they are.
fn sum() -> u64 {
    let files = [
        include_str!("lib.rs"),
        include_str!("partition.rs"),
        include_str!("shapes.rs"),
    ];
    let lines = files.iter().flat_map(|file| file.lines());
    let code = lines
        .map(str::trim)
        .filter(|line| !line.starts_with("//") && !line.starts_with("pub const SPEAKS"));
    let bytes = code
        .flat_map(str::bytes)
        .filter(|byte| !byte.is_ascii_whitespace());
    // FNV-1a, which is the same everywhere and always.
    bytes.fold(0xcbf2_9ce4_8422_2325, |sum, byte| {
        (sum ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[test]
fn a_change_of_the_messages_raises_their_number() {
    let now = (crate::SPEAKS, sum());
    assert_eq!(
        now, LAST,
        "The messages changed. Raise SPEAKS if its comment says so, and then write both numbers on the left here."
    );
}
