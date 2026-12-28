//! A formula written in a row (D6): a fraction as `1/2`, a power as `x^2`.

use mainsheet_epub_syntax::{Node, NodeId, Tree};

/// What a formula says, in one row.
pub(crate) fn row(tree: &Tree, node: NodeId) -> String {
    let mut out = String::new();
    write(tree, node, &mut out);
    out
}

/// One part of a formula, in brackets if it is more than one sign.
fn part(tree: &Tree, node: Option<NodeId>, out: &mut String) {
    let Some(node) = node else { return };
    let mut own = String::new();
    write(tree, node, &mut own);
    let own = own.trim();
    let is_whole = own.chars().all(char::is_alphanumeric) || own.chars().nth(1).is_none();
    if is_whole {
        out.push_str(own);
    } else {
        out.push('(');
        out.push_str(own);
        out.push(')');
    }
}

/// (As deep as a chapter may be; its text once, and brackets.)
fn write(tree: &Tree, node: NodeId, out: &mut String) {
    let name = match tree.get(node) {
        Some(Node::Text(text)) => {
            let mut words = text.split_ascii_whitespace();
            out.extend(words.next());
            words.for_each(|word| {
                out.push(' ');
                out.push_str(word);
            });
            return;
        }
        Some(Node::Element(_, name)) => name,
        None => return,
    };
    let is_element = |node: &NodeId| matches!(tree.get(*node), Some(Node::Element(..)));
    let mut parts = tree.children(node).filter(is_element);
    let mut parted = |signs: &[&str]| {
        part(tree, parts.next(), out);
        for sign in signs {
            if let Some(next) = parts.next() {
                out.push_str(sign);
                part(tree, Some(next), out);
            }
        }
    };
    match name {
        "mfrac" => parted(&["/"]),
        "msup" | "mover" => parted(&["^"]),
        "msub" | "munder" => parted(&["_"]),
        "msubsup" | "munderover" => parted(&["_", "^"]),
        "msqrt" => {
            out.push('\u{221A}');
            let mut own = String::new();
            tree.children(node).for_each(|child| write(tree, child, &mut own));
            out.push('(');
            out.push_str(&own);
            out.push(')');
        }
        "mroot" => {
            let (base, index) = (parts.next(), parts.next());
            part(tree, base, out);
            out.push_str("^(1/");
            part(tree, index, out);
            out.push(')');
        }
        // What is said beside it for programs, and rooms without anything.
        "annotation" | "annotation-xml" | "mspace" | "mphantom" => {}
        "mtable" => {
            out.push('[');
            for (i, row) in parts.enumerate() {
                out.push_str(if i == 0 { "" } else { "; " });
                write(tree, row, out);
            }
            out.push(']');
        }
        "mtr" | "mlabeledtr" => {
            for (i, cell) in parts.enumerate() {
                out.push_str(if i == 0 { "" } else { ", " });
                write(tree, cell, out);
            }
        }
        "mo" => {
            let mut own = String::new();
            tree.children(node).for_each(|child| write(tree, child, &mut own));
            // Signs between two things have room.
            let is_between = matches!(
                own.as_str(),
                "=" | "+" | "\u{2212}" | "-" | "<" | ">" | "\u{2264}" | "\u{2265}"
            );
            out.push_str(if is_between { " " } else { "" });
            out.push_str(&own);
            out.push_str(if is_between { " " } else { "" });
        }
        _ => tree.children(node).for_each(|child| write(tree, child, out)),
    }
}
