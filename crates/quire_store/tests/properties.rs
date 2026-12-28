//! Laws of the format 1 codec that hold for every valid batch, checked on generated cases. The
//! vector tests replay what Node and Go wrote; these cover batches no vector holds.
//!
//! The seed is fixed, except in the gates' second test run, which starts from a new one and prints
//! it. A failure is a bug either way, not a flake. To look further, run with `PROPTEST_RNG_SEED=<number>` and `PROPTEST_CASES=<count>`.

use proptest::{collection::vec, prelude::*, sample::select, test_runner::RngSeed};
use quire_store::sync::format::*;
use serde_json::{Value, json};

fn config() -> ProptestConfig {
    let environment = ProptestConfig::default();
    let set = |name| std::env::var_os(name).is_some();
    ProptestConfig {
        cases: if set("PROPTEST_CASES") {
            environment.cases
        } else {
            500
        },
        rng_seed: if set("PROPTEST_RNG_SEED") {
            environment.rng_seed
        } else {
            RngSeed::Fixed(1)
        },
        failure_persistence: None,
        ..environment
    }
}

const DEVICE: &str = "office";
const NOTEBOOK: &str = "nb-properties";
/// The largest count the format accepts: JavaScript's largest safe integer.
const MAX_COUNT: u64 = (1 << 53) - 1;

fn expected() -> Expected<'static> {
    Expected {
        notebook: NOTEBOOK,
        device: DEVICE,
    }
}

fn text() -> impl Strategy<Value = String> {
    vec(
        select(vec![
            "a", "Z", " ", "\n", "\r\n", "\t", "\"", "\\", "\u{0}", "\u{e9}", "e\u{301}", "🙂",
            "اردو", "\u{2028}", "\u{fffd}", "- [ ] ", "^b-1",
        ]),
        0..12,
    )
    .prop_map(|pieces| pieces.concat())
}

fn count() -> impl Strategy<Value = u64> {
    prop_oneof![0..4u64, any::<u32>().prop_map(u64::from), Just(MAX_COUNT)]
}

/// A value the format does not know, which a reader must carry through.
fn unknown() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i32>().prop_map(Value::from),
        text().prop_map(Value::from),
    ];
    leaf.prop_recursive(3, 16, 4, |inner| {
        prop_oneof![
            vec(inner.clone(), 0..4).prop_map(Value::from),
            vec((text(), inner), 0..4)
                .prop_map(|members| Value::Object(members.into_iter().collect())),
        ]
    })
}

/// The content fields of a revision, which its ID names.
fn content() -> impl Strategy<Value = Value> {
    (
        "[a-z]{1,8}",
        vec(any::<u16>(), 0..=16),
        count(),
        text(),
        text(),
        any::<bool>(),
    )
        .prop_map(|(page, parents, generation, path, text, deleted)| {
            let mut parents: Vec<String> = parents
                .into_iter()
                .map(|parent| sha256(parent.to_string()))
                .collect();
            parents.sort();
            parents.dedup();
            json!({"page": page, "parents": parents, "generation": generation, "path": path, "text": text, "deleted": deleted})
        })
}

fn revision() -> impl Strategy<Value = Value> {
    (content(), count(), unknown()).prop_map(|(mut revision, created, unknown)| {
        revision["id"] = revision_id(&revision).unwrap().into();
        revision["created"] = created.into();
        revision["device"] = DEVICE.into();
        revision["later"] = unknown;
        revision
    })
}

fn batch() -> impl Strategy<Value = Value> {
    (
        prop_oneof![Just(1u32), 2..=999_999_999u32],
        count(),
        vec(revision(), 0..4),
        vec((any::<u16>(), select(vec!["", ".png", ".pdf"])), 0..3),
        unknown(),
    )
        .prop_map(|(seq, created, revisions, attachments, unknown)| {
            let attachments: Vec<String> = attachments
                .into_iter()
                .map(|(name, extension)| sha256(name.to_string()) + extension)
                .collect();
            json!({
                "notebook": NOTEBOOK,
                "device": DEVICE,
                "seq": seq,
                "previous": if seq == 1 { Value::Null } else { sha256(seq.to_string()).into() },
                "created": created,
                "revisions": revisions,
                "attachments": attachments,
                "later": unknown,
            })
        })
}

proptest! {
    #![proptest_config(config())]

    /// A batch reads back as it was written, with the fields the format does not know, under a
    /// name that states its sequence and the hash of its canonical text; writing what was read
    /// gives the same bytes.
    #[test]
    fn a_batch_reads_back_as_written(batch in batch()) {
        let encoded = encode(&batch, Kind::Batch).unwrap();
        let mut written = batch.clone();
        written["format"] = 1.into();
        let text = canonical(&written).unwrap();
        prop_assert_eq!(&encoded.hash, &sha256(&text));
        prop_assert_eq!(
            &encoded.name,
            &format!("{:09}-{}.qlog.zst", batch["seq"].as_u64().unwrap(), encoded.hash)
        );
        let decoded = decode(&encoded.name, &encoded.data, Kind::Batch, expected()).unwrap();
        prop_assert_eq!(&decoded.hash, &encoded.hash);
        prop_assert_eq!(decoded.value.canonical().unwrap(), text);
        let again = encode(&decoded.value, Kind::Batch).unwrap();
        prop_assert_eq!((again.name, again.hash, again.data), (encoded.name, encoded.hash, encoded.data));
    }

    /// A damaged file is refused or reads as what was written, never as something else, and a
    /// batch is refused under another notebook, device, or sequence.
    #[test]
    fn a_damaged_or_misplaced_batch_never_reads_as_other_content(
        batch in batch(),
        at in any::<prop::sample::Index>(),
        flip in 1..=255u8,
    ) {
        let encoded = encode(&batch, Kind::Batch).unwrap();
        let text = decode(&encoded.name, &encoded.data, Kind::Batch, expected())
            .unwrap()
            .value
            .canonical()
            .unwrap();
        let mut damaged = encoded.data.clone();
        damaged[at.index(encoded.data.len())] ^= flip;
        if let Ok(read) = decode(&encoded.name, &damaged, Kind::Batch, expected()) {
            prop_assert_eq!(read.value.canonical().unwrap(), text);
        }
        let truncated = &encoded.data[..at.index(encoded.data.len())];
        prop_assert!(decode(&encoded.name, truncated, Kind::Batch, expected()).is_err());
        for other in [
            Expected { notebook: "nb-other", device: DEVICE },
            Expected { notebook: NOTEBOOK, device: "home" },
        ] {
            prop_assert!(decode(&encoded.name, &encoded.data, Kind::Batch, other).is_err());
        }
        let seq = batch["seq"].as_u64().unwrap();
        let moved = format!("{:09}-{}.qlog.zst", seq % 999_999_999 + 1, encoded.hash);
        prop_assert!(decode(&moved, &encoded.data, Kind::Batch, expected()).is_err());
    }

    /// A revision's ID names its content alone: the order of its parents, who saved it, when,
    /// and fields the format does not know leave it unchanged, and any content field changes it.
    #[test]
    fn a_revision_id_names_the_content_alone(
        content in content(),
        created in count(),
        unknown in unknown(),
        changed in 0..6usize,
    ) {
        let id = revision_id(&content).unwrap();
        let mut same = content.clone();
        same["parents"].as_array_mut().unwrap().reverse();
        same["created"] = created.into();
        same["device"] = "home".into();
        same["id"] = "stale".into();
        same["later"] = unknown;
        prop_assert_eq!(&revision_id(&same).unwrap(), &id);

        let mut other = content.clone();
        match changed {
            0 => other["page"] = format!("{}x", content["page"].as_str().unwrap()).into(),
            1 => other["parents"].as_array_mut().unwrap().push(sha256("another parent").into()),
            2 => other["generation"] = ((content["generation"].as_u64().unwrap() + 1) % MAX_COUNT).into(),
            3 => other["path"] = format!("{}x", content["path"].as_str().unwrap()).into(),
            4 => other["text"] = format!("{}x", content["text"].as_str().unwrap()).into(),
            _ => other["deleted"] = (!content["deleted"].as_bool().unwrap()).into(),
        }
        prop_assume!(other["parents"].as_array().unwrap().len() <= 16);
        prop_assert_ne!(&revision_id(&other).unwrap(), &id);
    }

    /// A page's ID ignores letter case and Unicode normalization, as file systems do.
    #[test]
    fn a_page_id_ignores_case_and_normalization(path in text()) {
        use unicode_normalization::UnicodeNormalization;
        let id = page_id_for_path(&path);
        prop_assert_eq!(&page_id_for_path(&path.nfd().collect::<String>()), &id);
        prop_assert_eq!(&page_id_for_path(&path.nfc().collect::<String>()), &id);
        prop_assert_eq!(&page_id_for_path(&path.to_lowercase()), &id);
    }
}
