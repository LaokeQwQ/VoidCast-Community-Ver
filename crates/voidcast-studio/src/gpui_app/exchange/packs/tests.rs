use super::*;
use crate::real_midi::DrumPhrase;

fn look() -> Look {
    Look {
        version: 1,
        name: "海边".into(),
        author: "Local".into(),
        tags: vec!["sunrise".into()],
        bpm: 124.,
        layers: [Some(2), None, None, Some(3)],
    }
}
fn package_hash(card: &Inspection) -> &str {
    let Some(content::Origin::Package(package)) = &card.source else {
        panic!("expected a package")
    };
    &package.hash
}

fn sources() -> [Item; 4] {
    let rack = Entry::create("Silk", &crate::fx::PRESETS.last().unwrap().rack()).unwrap();
    [
        Item::Scene(look()),
        Item::filter(rack, true).unwrap(),
        Item::Gesture(DrumPhrase::single_hold(0, 2, 6, 99).unwrap()),
        Item::mapping(&default_user_midi_router().export_json(), false).unwrap(),
    ]
}

#[test]
fn all_four_templates_roundtrip_from_bounded_files_no_clobber() {
    let tmp = tempfile::tempdir().unwrap();
    for (i, item) in sources().into_iter().enumerate() {
        let card = Inspection::create(format!("一个插件 · {i}"), item);
        let data = card.encode(100, false).unwrap();
        let file = tmp.path().join(format!("{i}.voidpkg"));
        content::publish(&file, &data, false).unwrap();
        assert!(content::publish(&file, b"do not replace", false).is_err());
        let other = content::inspect(&file, true).unwrap();
        assert_eq!(other.encode(100, true).unwrap(), data);
        let hash = package_hash(&other);
        assert_eq!(hash.len(), 64);
        match (&card.item, &other.item) {
            (Item::Scene(a), Item::Scene(b)) => assert_eq!(a, b),
            (Item::Gesture(a), Item::Gesture(b)) => assert_eq!(a, b),
            (Item::Filter(a, _), Item::Filter(b, _)) => assert_eq!(a, b),
            (Item::Map(a), Item::Map(b)) => assert_eq!(a.json, b.json),
            _ => panic!("wrong profile"),
        }
    }
}

#[test]
fn wet_amount_scales_a_copy_without_changing_gates_or_the_source() {
    let src = crate::fx::PRESETS.last().unwrap().rack();
    let item = Item::filter(Entry::create(&"夜".repeat(48), &src).unwrap(), true).unwrap();
    assert!(item.scaled(0).is_none());
    assert!(item.scaled(101).is_none());
    let edited = item.scaled(50).unwrap().rack().unwrap();
    for (new, old) in edited.iter().zip(src.iter()) {
        assert_eq!(new.kind_id, old.kind_id);
        assert_eq!(new.trigger, old.trigger);
        assert_eq!(new.opacity, old.opacity * 0.5);
    }
    assert_eq!(
        item.scaled(100).unwrap().rack().unwrap()[0].opacity,
        src[0].opacity
    );
}

#[test]
fn invalid_content_cannot_be_imported_even_with_a_valid_manifest_and_hash() {
    use crate::voidpkg::{Kind, encode};
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("item.voidpkg");
    let mut l = look();
    l.layers = [Some(99); 4];
    let tests = [
        (
            Kind::ShowTemplate,
            serde_json::to_vec(&content::Template::LookV1(l)).unwrap(),
        ),
        (
            Kind::ShowTemplate,
            br#"{"profile":"gesture-v1","content":{"hits":[]}}"#.to_vec(),
        ),
        (
            Kind::ShowTemplate,
            br#"{"profile":"try-v2","content":{}}"#.to_vec(),
        ),
        (Kind::ControllerMap, br#"{"bindings":[]}"#.to_vec()),
        (
            Kind::ControllerMap,
            br#"{"bindings":[{"target":"BOGUS"}]}"#.to_vec(),
        ),
        (
            Kind::ShowTemplate,
            default_user_midi_router().export_json().into_bytes(),
        ),
    ];
    for (kind, bytes) in tests {
        std::fs::write(&file, encode(kind, "Test", &bytes).unwrap()).unwrap();
        assert!(content::inspect(&file, false).is_err());
    }
}

#[test]
fn standalone_fx_uses_the_preset_reader_not_the_package_identity() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Blue.VOIDFX");
    let entry = Entry::create("夜景", &crate::fx::PRESETS.last().unwrap().rack()).unwrap();
    entry.export(&path).unwrap();
    let before = std::fs::read(&path).unwrap();
    let card = content::inspect(&path, false).unwrap();
    assert!(matches!(card.source, Some(content::Origin::PresetFile)));
    assert_eq!(card.item.scaled(100), Some(entry));
    assert!(card.item.scaled(50).is_some());
    assert_eq!(std::fs::read(&path).unwrap(), before);

    let other = dir.path().join("misnamed.txt");
    std::fs::write(&other, &before).unwrap();
    assert!(content::inspect(&other, true).is_err());
    let mut padded = before;
    padded.resize(24 * 1024 + 1, b' ');
    std::fs::write(&path, padded).unwrap();
    assert!(content::inspect(&path, true).is_err());
    std::fs::write(&path, b"{}").unwrap();
    assert!(content::inspect(&path, false).is_err());
}

#[test]
fn repeated_import_opens_the_matching_copy_without_touching_namesakes() {
    let mut rack = crate::fx::PRESETS.last().unwrap().rack();
    let long = "画".repeat(48);
    let incoming = Entry::create(&long, &rack).unwrap();
    assert_eq!(preset_action(&incoming, &[]), PresetAction::Add);
    assert_eq!(
        preset_action(&incoming, std::slice::from_ref(&incoming)),
        PresetAction::View(long.clone())
    );
    rack[0].opacity = if rack[0].opacity > 0.5 { 0.4 } else { 0.8 };
    let first = Entry::create(&long, &rack).unwrap();
    let mut saved = vec![first.clone()];
    let PresetAction::Copy(name) = preset_action(&incoming, &saved) else {
        panic!("expected a copy");
    };
    assert_eq!(name.chars().count(), 48);
    assert_eq!(name, format!("{} 2", "画".repeat(46)));
    assert!(same_family(&long, &name));
    assert!(same_family("Club 7", "CLUB 7 10"));
    assert!(!same_family("Club 7", "Club 7 02"));
    assert!(!same_family("Club 7", "Club 7 1"));
    assert!(!same_family("Club 7", "Club 7 #2"));
    let mut copy = incoming.clone();
    copy.name = name.clone();
    saved.insert(0, copy);
    assert_eq!(preset_action(&incoming, &saved), PresetAction::View(name));
    assert_eq!(saved[1], first);
    let mut unrelated = incoming;
    unrelated.name = "Night".into();
    assert_eq!(preset_action(&unrelated, &saved), PresetAction::Add);
}

#[test]
fn wrong_file_can_restore_the_mix_but_not_a_stale_save_or_slot_confirmation() {
    let mut desk = Desk::default();
    let [_, fx, _, _] = sources();
    desk.new_card(Inspection::create("First".into(), fx));
    desk.mix = 50;
    let old = desk.revision;
    let preview = desk.active.clone().unwrap();
    let request = desk.request();
    assert!(desk.complete(request));
    desk.failed_open("wrong file");
    assert!(desk.active.is_none());
    assert!(!desk.current(old));
    let stale = desk.revision;
    desk.failed_open("wrong file again");
    assert!(!desk.resume_previous(stale));
    assert!(desk.resume_previous(desk.revision));
    assert!(Arc::ptr_eq(&preview, desk.active.as_ref().unwrap()));
    assert_eq!(desk.mix, 50);
    assert!(desk.status.is_none());
    assert!(!desk.resume_previous(desk.revision));
    let [_, _, _, map] = sources();
    desk.new_card(Inspection::create("Map".into(), map));
    desk.map_slot = Some(Slot::A);
    desk.failed_open("multiple files");
    assert!(desk.resume_previous(desk.revision));
    assert!(desk.map_slot.is_none());
    desk.failed_open("wrong file");
    desk.dismiss();
    assert!(desk.previous.is_none());
}

#[test]
fn stale_dialog_completion_cannot_retarget_a_new_or_dismissed_card() {
    let mut d = Desk::default();
    d.new_card(Inspection::create("a".into(), Item::Scene(look())));
    let a = d.request();
    assert!(!d.current(a));
    d.dismiss();
    assert!(!d.complete(a));
    d.new_card(Inspection::create("b".into(), Item::Scene(look())));
    let b = d.request();
    assert!(!d.complete(a));
    assert!(d.busy);
    assert!(d.complete(b));
    assert!(!d.complete(b));
    assert!(d.current(b));
}

#[test]
#[ignore = "External Go sdk interchange: new fixture directory only"]
fn interchange_four_plugin_profiles() {
    let dir = PathBuf::from(std::env::var_os("VOIDCAST_PACK_FIXTURES").unwrap());
    for (i, item) in sources().into_iter().enumerate() {
        let card = Inspection::create(format!("演出 · {i}"), item);
        let file = dir.join(format!("rust-{i}.voidpkg"));
        let go = dir.join(format!("go-{i}.voidpkg"));
        if std::env::var_os("VOIDCAST_PACK_READBACK").is_some() {
            let a = content::inspect(&file, false).unwrap();
            let b = content::inspect(&go, true).unwrap();
            assert_eq!(package_hash(&a), package_hash(&b));
            assert_eq!(
                card.encode(100, false).unwrap(),
                b.encode(100, true).unwrap()
            );
        } else {
            content::publish(&file, &card.encode(100, false).unwrap(), false).unwrap();
        }
    }
}
