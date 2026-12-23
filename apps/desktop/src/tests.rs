use super::*;

#[test]
fn a_window_that_does_not_open_names_the_other_way() {
    let refusal = window_refusal(false, "no matching configuration").to_string();
    for part in ["no window could be opened: no matching configuration", "OpenGL 2.0", "--picture"] {
        assert!(refusal.contains(part), "{refusal}");
    }
    let refusal = window_refusal(true, "lost").to_string();
    assert!(refusal.contains("the window stopped: lost") && !refusal.contains("--picture"), "{refusal}");
}

#[test]
fn the_title_of_the_window_has_no_control_characters() {
    assert_eq!(window_title("Chip 1"), "Chip 1 - SiliconCraft");
    assert_eq!(window_title("a\0b\n"), "a\\0b\\n - SiliconCraft");
}

#[test]
fn the_text_of_a_panic_is_kept() {
    assert_eq!(panic_text(&"plain"), "plain");
    assert_eq!(panic_text(&"made".to_owned()), "made");
    assert_eq!(panic_text(&5), "an unknown error");
}
