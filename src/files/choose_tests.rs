use super::*;

#[test]
fn saving_asks_before_it_replaces_and_refuses_bad_names() {
    let root = std::env::temp_dir().join(format!("filewiz-save-{}", std::process::id()));
    std::fs::create_dir_all(root.join("folder")).unwrap();
    std::fs::write(root.join("there.txt"), "x").unwrap();
    let new = root.join("new.txt");
    assert_eq!(
        judge_save(&root, b"new.txt"),
        Verdict::Done(vec![new.clone()])
    );
    let there = judge_save(&root, b"there.txt");
    assert!(matches!(there, Verdict::Replace(..)), "{there:?}");
    let folder = root.join("folder");
    assert_eq!(judge_save(&root, b"folder"), Verdict::Enter(folder));
    for name in [&b""[..], b".", b"..", b"a/b", &[b'a'; 300]] {
        assert!(matches!(judge_save(&root, name), Verdict::No(_)));
    }
    let names = ["new.txt".into(), "other".into()];
    let both = vec![new, root.join("other")];
    assert_eq!(judge_into(&root, &names), Verdict::Done(both));
    let taken = judge_into(&root, &["there.txt".into()]);
    assert!(matches!(taken, Verdict::Replace(..)), "{taken:?}");
    assert!(matches!(
        judge_into(&root, &["folder".into()]),
        Verdict::No(_)
    ));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn the_answer_holds_only_what_was_chosen() {
    let request = Request::read(
        br#"{"choices":[{"id":"c","label":"C","options":[],"value":"true"}],
             "filters":[{"name":"A","rules":[[0,"*.a"]]}],"title":"One\nTwo"}"#,
    )
    .unwrap();
    let slot = Slot::default();
    let kinds = Kinds::read(&request.filters, &[]);
    let context = egui::Context::default();
    let mut choosing = Choosing::new(context, request, kinds, slot.clone());
    assert_eq!(
        (choosing.title.as_str(), choosing.accept.as_str()),
        ("One Two", "Open")
    );
    choosing.finish(&["/a/b c".into()], "/a".into());
    let (answer, _) = slot.lock().unwrap().take().unwrap();
    assert_eq!(answer.uris, ["file:///a/b%20c"]);
    assert_eq!(answer.filter, Some(0));
    assert_eq!(answer.choices, [("c".to_owned(), "true".to_owned())]);
}
