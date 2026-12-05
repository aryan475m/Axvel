//! Tree-sitter AST symbol definition and identifier reference extraction.

use std::collections::BTreeSet;

use tree_sitter::{Node, Parser};

use crate::error::CodeError;
use crate::repo_map::languages::SupportedLanguage;

/// Extracted symbol definition inside a source file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolDef {
    /// Symbol name (e.g. `parse_gguf_header`).
    pub name: String,
    /// Short kind label (e.g. `"fn"`, `"struct"`, `"class"`, `"interface"`).
    pub kind: &'static str,
    /// 1-based starting line number.
    pub line: usize,
    /// Concise single-line signature summary.
    pub signature: String,
}

/// Extracted symbols and identifier references from one file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileSymbols {
    /// Defined top-level / member symbols in source order.
    pub definitions: Vec<SymbolDef>,
    /// Distinct identifier names referenced within the file.
    pub references: BTreeSet<String>,
}

/// Parse `source` with `lang` and extract symbol definitions and identifier references.
pub fn extract_file_symbols(
    lang: SupportedLanguage,
    source: &str,
) -> Result<FileSymbols, CodeError> {
    let mut parser = Parser::new();
    parser
        .set_language(&lang.tree_sitter_language())
        .map_err(|err| CodeError::TreeSitter(err.to_string()))?;

    let tree = parser
        .parse(source, None)
        .ok_or_else(|| CodeError::TreeSitter("parser returned no syntax tree".into()))?;

    let mut out = FileSymbols::default();
    let bytes = source.as_bytes();
    walk_node(tree.root_node(), lang, source, bytes, &mut out);

    // Exclude identifiers that are only local definition names? Keep all references so
    // cross-file graph edges link callers to files defining those symbols.
    Ok(out)
}

fn walk_node(
    node: Node<'_>,
    lang: SupportedLanguage,
    source: &str,
    bytes: &[u8],
    out: &mut FileSymbols,
) {
    let kind = node.kind();

    if let Some((sym_kind, name_node)) = classify_definition(node, lang)
        && let Ok(name_raw) = name_node.utf8_text(bytes)
    {
        let name = name_raw.trim().to_owned();
        if !name.is_empty() {
            let line = node.start_position().row + 1;
            let signature = first_line_signature(source, node.start_byte(), node.end_byte());
            out.definitions.push(SymbolDef {
                name,
                kind: sym_kind,
                line,
                signature,
            });
        }
    }

    if is_reference_node(kind)
        && let Ok(ident) = node.utf8_text(bytes)
    {
        let trimmed = ident.trim();
        if trimmed.len() >= 2
            && trimmed
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            out.references.insert(trimmed.to_owned());
        }
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_node(child, lang, source, bytes, out);
    }
}

fn classify_definition<'a>(
    node: Node<'a>,
    lang: SupportedLanguage,
) -> Option<(&'static str, Node<'a>)> {
    let kind = node.kind();
    match lang {
        SupportedLanguage::Rust => match kind {
            "function_item" | "function_signature_item" => {
                Some(("fn", node.child_by_field_name("name")?))
            }
            "struct_item" => Some(("struct", node.child_by_field_name("name")?)),
            "enum_item" => Some(("enum", node.child_by_field_name("name")?)),
            "trait_item" => Some(("trait", node.child_by_field_name("name")?)),
            "impl_item" => Some(("impl", node.child_by_field_name("type")?)),
            "type_item" => Some(("type", node.child_by_field_name("name")?)),
            "mod_item" => Some(("mod", node.child_by_field_name("name")?)),
            _ => None,
        },
        SupportedLanguage::Python => match kind {
            "function_definition" => Some(("def", node.child_by_field_name("name")?)),
            "class_definition" => Some(("class", node.child_by_field_name("name")?)),
            _ => None,
        },
        SupportedLanguage::TypeScript | SupportedLanguage::Tsx | SupportedLanguage::JavaScript => {
            match kind {
                "function_declaration" | "generator_function_declaration" => {
                    Some(("fn", node.child_by_field_name("name")?))
                }
                "method_definition" => Some(("method", node.child_by_field_name("name")?)),
                "class_declaration" => Some(("class", node.child_by_field_name("name")?)),
                "interface_declaration" => Some(("interface", node.child_by_field_name("name")?)),
                "type_alias_declaration" => Some(("type", node.child_by_field_name("name")?)),
                "enum_declaration" => Some(("enum", node.child_by_field_name("name")?)),
                _ => None,
            }
        }
        SupportedLanguage::C | SupportedLanguage::Cpp => match kind {
            "function_definition" => {
                let decl = node.child_by_field_name("declarator")?;
                let name = extract_c_declarator_name(decl)?;
                Some(("fn", name))
            }
            "struct_specifier" => {
                // Only record struct definitions that have a field_declaration_list body.
                let _ = node.child_by_field_name("body")?;
                Some(("struct", node.child_by_field_name("name")?))
            }
            "class_specifier" => {
                let _ = node.child_by_field_name("body")?;
                Some(("class", node.child_by_field_name("name")?))
            }
            "enum_specifier" => {
                let _ = node.child_by_field_name("body")?;
                Some(("enum", node.child_by_field_name("name")?))
            }
            _ => None,
        },
    }
}

fn extract_c_declarator_name(node: Node<'_>) -> Option<Node<'_>> {
    match node.kind() {
        "identifier" | "field_identifier" | "qualified_identifier" => Some(node),
        _ => {
            if let Some(inner) = node.child_by_field_name("declarator") {
                return extract_c_declarator_name(inner);
            }
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                if let Some(found) = extract_c_declarator_name(child) {
                    return Some(found);
                }
            }
            None
        }
    }
}

fn is_reference_node(kind: &str) -> bool {
    matches!(
        kind,
        "identifier" | "type_identifier" | "field_identifier" | "property_identifier"
    )
}

fn first_line_signature(source: &str, start: usize, end: usize) -> String {
    let slice = &source[start.min(source.len())..end.min(source.len())];
    let first = slice.lines().next().unwrap_or("").trim();
    let cleaned = first.trim_end_matches('{').trim();
    if cleaned.chars().count() > 100 {
        let mut s: String = cleaned.chars().take(97).collect();
        s.push_str("...");
        s
    } else {
        cleaned.to_owned()
    }
}
