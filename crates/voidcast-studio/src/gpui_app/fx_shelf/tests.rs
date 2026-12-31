use super::*;

fn rack() -> Rack {
    vec![crate::fx::new_slot(0).unwrap()]
}

#[test]
fn all_factory_racks_are_visible_and_bilingual_without_assuming_a_count() {
    let cards = Card::factory();
    assert_eq!(cards.len(), crate::fx::PRESETS.len());
    let mut seen = 0;
    for chunk in cards.chunks(PAGE) {
        for card in chunk {
            assert_eq!(card.id, Id::Factory(seen));
            assert!(crate::fx::validate(&card.rack));
            assert!(card.matches(Group::All, ""));
            for lang in [Locale::EnUs, Locale::ZhCn] {
                assert!(card.matches(Group::All, &card.name(lang).to_lowercase()));
                assert!(!card.usage(lang).is_empty());
            }
            assert!(Group::ALL[1..].iter().any(|&group| card.matches(group, "")));
            seen += 1;
        }
    }
    assert_eq!(seen, cards.len());
    assert_eq!(page_bounds(0, 13), (0, 1));
    assert_eq!(page_bounds(PAGE + 1, usize::MAX), (1, 2));
    assert_eq!(page_bounds(PAGE, 1), (0, 1));
}

#[test]
fn narrow_factory_and_local_results_keep_real_text_in_both_lines() {
    let name = "慢摇试验 · 鼓组印刷 · 50% · 很长的本机预设名字 · Live";
    let local = Card::local(&[Entry::create(name, &rack()).unwrap()]);
    assert!(local[0].matches(Group::All, "印刷"));
    for card in Card::factory().iter().chain(&local) {
        for locale in [Locale::ZhCn, Locale::EnUs] {
            let title = card.name(locale);
            let info = format!("{} FX · {}", card.rack.len(), card.usage(locale));
            for pane in [240., 307., 430.] {
                for line in [title, info.as_str()] {
                    let caption = view::shelf_caption(line, pane, 13., false);
                    let prefix = caption.trim_end_matches('…');
                    assert!(!prefix.is_empty() && line.starts_with(prefix));
                    assert_eq!(view::shelf_caption(line, pane, 13., true), line);
                }
            }
        }
    }
    assert!(view::shelf_caption(name, 307., 12., false).starts_with("慢摇试验"));
}

#[test]
fn preset_name_is_selected_only_on_first_uninterrupted_focus() {
    let name = "我的效果组";
    let mut seed = Some(name.to_string());
    assert_eq!(
        initial_selection(&mut seed, &InputEvent::Focus).as_deref(),
        Some(name)
    );
    assert_eq!(initial_selection(&mut seed, &InputEvent::Focus), None);
    for event in [InputEvent::Change, InputEvent::Blur] {
        let mut seed = Some(name.to_string());
        assert_eq!(initial_selection(&mut seed, &event), None);
        assert_eq!(initial_selection(&mut seed, &InputEvent::Focus), None);
    }
}

#[test]
fn categories_follow_active_audio_and_sequence_not_the_preset_index_or_name() {
    let mut fx = rack();
    fx[0].trigger = crate::fx::Trigger::Vocal;
    fx[0].sequence.enabled = true;
    let card = |r: &Rack| {
        Card::local(&[Entry::create("Encore", r).unwrap()])
            .pop()
            .unwrap()
    };
    assert!(card(&fx).matches(Group::Audio, "人声 encore"));
    assert!(card(&fx).matches(Group::Beat, "vocal"));
    assert!(!card(&fx).matches(Group::Free, ""));
    fx[0].bypassed = true;
    assert!(card(&fx).matches(Group::Free, ""));
    assert!(!card(&fx).matches(Group::Audio, ""));
    fx[0].bypassed = false;
    fx[0].sequence.enabled = false;
    fx[0].trigger = crate::fx::Trigger::Off;
    fx[0].mod_source = ModSource::Env;
    assert!(card(&fx).matches(Group::Audio, ""));
    assert!(!card(&fx).matches(Group::Beat, ""));
}

#[test]
fn preserve_preexisting_queued_compared_or_edited_drafts_and_changed_program() {
    let mut ws = StudioWorkspace::new();
    ws.arena.show_test_card = false;
    ws.arena.effects_stack.clear();
    assert_eq!(Gate::get(FxTarget::Program, &ws, None), Gate::Preview);
    assert!(ws.audition_rack(rack()));
    assert_eq!(Gate::get(FxTarget::Preview, &ws, None), Gate::KeepDraft);
    let trial = Trial::started(&ws, local_card());
    let state = |ws: &StudioWorkspace| Gate::get(FxTarget::Preview, ws, Some(&trial));
    assert_eq!(state(&ws), Gate::Preview);
    ws.arena.audition.next_beat = true;
    assert_eq!(state(&ws), Gate::Queued);
    assert!(ws.arena.audition.next_beat);
    ws.arena.audition.next_beat = false;
    ws.arena.audition.compare = true;
    assert_eq!(state(&ws), Gate::Compare);
    ws.arena.audition.compare = false;
    ws.arena.effects_stack = rack();
    assert_eq!(state(&ws), Gate::KeepDraft);
    ws.arena.effects_stack.clear();
    ws.arena.audition.draft.as_mut().unwrap()[0].opacity = 0.12;
    assert_eq!(state(&ws), Gate::KeepDraft);
    assert_eq!(ws.edited_rack()[0].opacity, 0.12);
    ws.arena.audition.draft = Some(rack());
    ws.arena.project_generation += 1;
    assert_eq!(state(&ws), Gate::KeepDraft);
    ws.cancel_rack();
    assert_eq!(Gate::get(FxTarget::Layer(0), &ws, None), Gate::Live);
    ws.arena.freeze_hold = true;
    assert_eq!(Gate::get(FxTarget::Layer(0), &ws, None), Gate::Locked);
    ws.arena.freeze_hold = false;
    ws.mode = StudioMode::OnAir;
    assert_eq!(Gate::get(FxTarget::Layer(0), &ws, None), Gate::Locked);
}

#[test]
fn live_confirmation_rechecks_rack_project_and_whole_entry_and_rejects_double_clicks() {
    let mut ws = StudioWorkspace::new();
    let target = FxTarget::Layer(0);
    ws.arena.layer_effects[0].clear();
    let key = Key::new(target, &ws);
    let mut bank = [Entry::create("Show", &rack()).unwrap()];
    let opened = Instant::now();
    let confirm = Confirmation {
        action: Action::Use,
        key,
        before: vec![],
        opened,
        card: Card::local(&bank).pop().unwrap(),
    };
    assert!(confirm.current(key, target, &ws, &bank));
    assert!(!confirm.ready(1, opened + Duration::from_millis(120)));
    assert!(!confirm.ready(2, opened + Duration::from_secs(1)));
    assert!(confirm.ready(1, opened + Duration::from_secs(1)));
    ws.arena.layer_effects[0] = rack();
    assert!(!confirm.current(key, target, &ws, &bank));
    ws.arena.layer_effects[0].clear();
    ws.arena.project_generation += 1;
    assert!(!confirm.current(Key::new(target, &ws), target, &ws, &bank));
    let mut other = rack();
    other[0].bypassed = true;
    bank[0] = Entry::create("Show", &other).unwrap();
    assert!(!confirm.card.current(&bank));
    assert!(!confirm.card.current(&[]));
}

#[test]
fn naming_a_preview_never_follows_changed_fx_or_falls_back_to_program() {
    let mut ws = StudioWorkspace::new();
    assert!(ws.audition_rack(rack()));
    let draft = NameDraft {
        key: Key::new(FxTarget::Preview, &ws),
        rack: rack(),
        source: Some(FxTarget::Preview),
    };
    assert!(draft.matches(FxScope::Composition, &ws));
    ws.arena.audition.draft.as_mut().unwrap()[0].bypassed = true;
    assert!(!draft.matches(FxScope::Composition, &ws));
    assert!(!draft.rack[0].bypassed);
    ws.cancel_rack();
    ws.arena.effects_stack = draft.rack.clone();
    assert!(!draft.matches(FxScope::Composition, &ws));
}

#[test]
fn imported_rack_stays_an_independent_copy_bound_to_its_original_project() {
    let mut ws = StudioWorkspace::new();
    let draft = NameDraft {
        key: Key::new(FxTarget::Program, &ws),
        rack: rack(),
        source: None,
    };
    ws.arena.effects_stack.clear();
    assert!(draft.matches(FxScope::Composition, &ws));
    assert!(!draft.matches(FxScope::Layer, &ws));
    ws.arena.project_generation = ws.arena.project_generation.wrapping_add(1);
    assert!(!draft.matches(FxScope::Composition, &ws));
    assert_eq!(draft.rack, rack());
}

#[test]
fn closing_resets_temporary_ownership_but_never_clears_an_in_flight_write() {
    let mut shelf = Shelf {
        io: true,
        trial: Some(Trial::started(&StudioWorkspace::new(), local_card())),
        detail: Some(Id::Local(1)),
        ..Shelf::default()
    };
    shelf.close();
    assert!(shelf.busy());
    assert!(shelf.detail.is_none() && shelf.trial.is_none());
}

fn local_card() -> Card {
    Card::local(&[Entry::create("Encore", &rack()).unwrap()])
        .pop()
        .unwrap()
}

#[test]
fn only_the_auditioned_name_is_highlighted_even_after_local_insertion() {
    let mut ws = StudioWorkspace::new();
    assert!(ws.audition_rack(rack()));
    let trial = Trial::started(&ws, local_card());
    let cards = Card::local(&[
        Entry::create("Duplicate", &rack()).unwrap(),
        Entry::create("Encore", &rack()).unwrap(),
    ]);
    assert!(!trial.selected(&ws, &cards[0]));
    assert!(trial.selected(&ws, &cards[1]));
    ws.arena.audition.next_beat = true;
    assert!(trial.selected(&ws, &cards[1]));
    assert_eq!(
        Gate::get(FxTarget::Preview, &ws, Some(&trial)),
        Gate::Queued
    );
    ws.arena.audition.draft.as_mut().unwrap()[0].bypassed = true;
    assert!(!trial.selected(&ws, &cards[1]));
}

#[test]
fn names_only_start_composition_previews_never_a_live_replace() {
    use command::Op;
    assert_eq!(Op::title(Gate::Preview), Op::Use);
    for gate in [
        Gate::Live,
        Gate::Compare,
        Gate::Locked,
        Gate::Queued,
        Gate::KeepDraft,
    ] {
        assert_eq!(Op::title(gate), Op::Details);
    }
    let mut ws = StudioWorkspace::new();
    ws.arena.blackout = true;
    assert_eq!(Gate::get(FxTarget::Program, &ws, None), Gate::Locked);
    ws.arena.blackout = false;
    ws.arena.global_bypass = true;
    assert_eq!(Gate::get(FxTarget::Layer(0), &ws, None), Gate::Locked);
}
