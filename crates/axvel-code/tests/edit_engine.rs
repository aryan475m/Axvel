use axvel_code::{
    CodeError, EditBlock, LineAnchor, LineEnding, MatchStrategy, apply_edits_in_memory, edit_file,
};
use proptest::prelude::*;
use tempfile::TempDir;

#[test]
fn matching_cascade_and_candidate_diagnostics() {
    // 1. Exact
    let src = "fn a() {\n    let x = 1;\n}\n";
    let (out, strats, le, bom) = apply_edits_in_memory(
        src,
        &[EditBlock {
            search: "    let x = 1;".into(),
            replace: "    let x = 2;".into(),
            anchor: None,
        }],
    )
    .expect("exact");
    assert_eq!(strats, vec![MatchStrategy::Exact]);
    assert_eq!(le, LineEnding::Lf);
    assert!(!bom);
    assert!(out.contains("let x = 2;"));

    // 2. Normalized trailing whitespace + CRLF
    let crlf_src = "\u{FEFF}fn b() {\r\n    let y = 10;   \r\n}\r\n";
    let (out2, strats2, le2, bom2) = apply_edits_in_memory(
        crlf_src,
        &[EditBlock {
            search: "fn b() {\n    let y = 10;\n}".into(),
            replace: "fn b() {\n    let y = 20;\n}".into(),
            anchor: None,
        }],
    )
    .expect("normalized ws + crlf + bom");
    assert_eq!(strats2, vec![MatchStrategy::NormalizedWhitespace]);
    assert_eq!(le2, LineEnding::CrLf);
    assert!(bom2);
    assert!(out2.starts_with('\u{FEFF}'));
    assert!(out2.contains("\r\n    let y = 20;\r\n"));

    // 3. Indent-relative
    let indented = "mod inner {\n    fn calc() {\n        let z = 3;\n        z + 1\n    }\n}\n";
    let (out3, strats3, _, _) = apply_edits_in_memory(
        indented,
        &[EditBlock {
            search: "fn calc() {\n    let z = 3;\n    z + 1\n}".into(),
            replace: "fn calc() {\n    let z = 4;\n    z + 2\n}".into(),
            anchor: None,
        }],
    )
    .expect("indent relative");
    assert_eq!(strats3, vec![MatchStrategy::IndentRelative]);
    assert!(out3.contains("    fn calc() {\n        let z = 4;\n        z + 2\n    }"));

    // 4. Fuzzy match (>= 0.92 similarity and >= 0.05 margin)
    let fuzzy_src = "fn compute_metrics_total(items: &[usize]) -> usize {\n    let mut accumulator_value = 0;\n    for item in items {\n        accumulator_value += *item;\n    }\n    accumulator_value\n}\n";
    let (out4, strats4, _, _) = apply_edits_in_memory(
        fuzzy_src,
        &[EditBlock {
            search: "fn compute_metrics_total(items: &[usize]) -> usize {\n    let mut accumulator_val = 0;\n    for item in items {\n        accumulator_value += *item;\n    }\n    accumulator_value\n}".into(),
            replace: "fn compute_metrics_total(items: &[usize]) -> usize {\n    items.iter().sum()\n}".into(),
            anchor: None,
        }],
    )
    .expect("fuzzy");
    assert_eq!(strats4, vec![MatchStrategy::Fuzzy]);
    assert!(out4.contains("items.iter().sum()"));

    // 5. Line-anchored fallback
    let anchor_src = "alpha()\nbeta_target_line()\ngamma()\n";
    let (out5, strats5, _, _) = apply_edits_in_memory(
        anchor_src,
        &[EditBlock {
            search: "completely_different_text()".into(),
            replace: "beta_replaced()".into(),
            anchor: Some(LineAnchor {
                anchor_line: 2,
                expected_prefix: "beta_target".into(),
            }),
        }],
    )
    .expect("line anchored");
    assert_eq!(strats5, vec![MatchStrategy::LineAnchored]);
    assert_eq!(out5, "alpha()\nbeta_replaced()\ngamma()\n");

    // 6. Ambiguity rejection returns candidate snippets
    let dup = "let v = 1;\nother();\nlet v = 1;\n";
    let ambig = apply_edits_in_memory(
        dup,
        &[EditBlock {
            search: "let v = 1;".into(),
            replace: "let v = 2;".into(),
            anchor: None,
        }],
    )
    .expect_err("ambiguous must fail");
    match ambig {
        CodeError::EditAmbiguous {
            matches,
            candidates,
            ..
        } => {
            assert_eq!(matches, 2);
            assert_eq!(candidates.len(), 2);
            assert_eq!(candidates[0].start_line, 1);
            assert_eq!(candidates[1].start_line, 3);
        }
        other => panic!("unexpected error: {other:?}"),
    }

    // 7. Not-found returns top <=3 candidate snippets
    let not_found = apply_edits_in_memory(
        "one\ntwo\nthree\nfour\n",
        &[EditBlock {
            search: "zzzzzzzz".into(),
            replace: "x".into(),
            anchor: None,
        }],
    )
    .expect_err("not found must fail");
    match not_found {
        CodeError::EditNotFound { candidates, .. } => {
            assert!(!candidates.is_empty() && candidates.len() <= 3);
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn edit_file_atomic_write_and_traversal_guard() {
    let dir = TempDir::new().expect("tempdir");
    let ws = dir.path().join("ws");
    std::fs::create_dir_all(&ws).expect("mkdir ws");
    let target = ws.join("sample.rs");
    std::fs::write(
        &target,
        "\u{FEFF}fn main() {\r\n    println!(\"old\");\r\n}\r\n",
    )
    .expect("write target");

    let outside = dir.path().join("outside.rs");
    std::fs::write(&outside, "secret\n").expect("write outside");

    // Path traversal outside workspace must fail.
    let err = edit_file(
        &ws,
        std::path::Path::new("../outside.rs"),
        &[EditBlock {
            search: "secret".into(),
            replace: "pwned".into(),
            anchor: None,
        }],
    )
    .expect_err("traversal must fail");
    assert!(matches!(err, CodeError::PathTraversal { .. }));

    // Contained edit writes atomically and preserves BOM + CRLF.
    let res = edit_file(
        &ws,
        std::path::Path::new("sample.rs"),
        &[EditBlock {
            search: "println!(\"old\");".into(),
            replace: "println!(\"new\");".into(),
            anchor: None,
        }],
    )
    .expect("edit file");
    assert!(res.had_bom);
    assert_eq!(res.line_ending, LineEnding::CrLf);
    let updated = std::fs::read_to_string(&target).expect("read updated");
    assert_eq!(
        updated,
        "\u{FEFF}fn main() {\r\n    println!(\"new\");\r\n}\r\n"
    );
}

proptest! {
    #[test]
    fn proptest_exact_edit_roundtrip_and_format_preservation(
        prefix_lines in prop::collection::vec("[a-zA-Z0-9_ ]{1,24}", 0..5),
        target_token in "[a-zA-Z]{6,12}",
        replacement_token in "[a-zA-Z]{6,12}",
        suffix_lines in prop::collection::vec("[a-zA-Z0-9_ ]{1,24}", 0..5),
        use_crlf in any::<bool>(),
        use_bom in any::<bool>(),
        trailing_nl in any::<bool>(),
    ) {
        prop_assume!(target_token != replacement_token);
        let marker = format!("UNIQUE_{target_token}");
        let new_marker = format!("UPDATED_{replacement_token}");
        prop_assume!(prefix_lines.iter().all(|l| !l.contains(&marker) && !l.contains(&new_marker)));
        prop_assume!(suffix_lines.iter().all(|l| !l.contains(&marker) && !l.contains(&new_marker)));

        let mut lines = prefix_lines;
        lines.push(marker.clone());
        lines.extend(suffix_lines);

        let sep = if use_crlf { "\r\n" } else { "\n" };
        let mut doc = lines.join(sep);
        if trailing_nl {
            doc.push_str(sep);
        }
        if use_bom {
            doc.insert(0, '\u{FEFF}');
        }

        let (edited, strats, le, had_bom) = apply_edits_in_memory(
            &doc,
            &[EditBlock {
                search: marker.clone(),
                replace: new_marker.clone(),
                anchor: None,
            }],
        ).expect("forward edit");

        prop_assert_eq!(strats, vec![MatchStrategy::Exact]);
        prop_assert_eq!(had_bom, use_bom);
        let has_newlines = doc.contains('\n');
        if use_crlf && has_newlines {
            prop_assert_eq!(le, LineEnding::CrLf);
        } else {
            prop_assert_eq!(le, LineEnding::Lf);
        }
        prop_assert_eq!(edited.starts_with('\u{FEFF}'), use_bom);
        prop_assert_eq!(edited.ends_with(sep), trailing_nl);

        let (reverted, _, _, _) = apply_edits_in_memory(
            &edited,
            &[EditBlock {
                search: new_marker,
                replace: marker,
                anchor: None,
            }],
        ).expect("reverse edit");
        prop_assert_eq!(reverted, doc);
    }

    #[test]
    fn proptest_duplicate_lines_reject_ambiguity(
        token in "[a-zA-Z0-9_]{4,12}",
        middle in "[a-zA-Z0-9_]{4,12}",
    ) {
        prop_assume!(token != middle);
        let doc = format!("{token}\n{middle}\n{token}\n");
        let res = apply_edits_in_memory(
            &doc,
            &[EditBlock {
                search: token,
                replace: "replaced".into(),
                anchor: None,
            }],
        );
        let is_ambiguous = matches!(res, Err(CodeError::EditAmbiguous { matches: 2, .. }));
        prop_assert!(is_ambiguous);
    }
}
