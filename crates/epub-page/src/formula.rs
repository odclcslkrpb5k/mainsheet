//! A formula written in a row (D6): a fraction as `1/2`, a power as `x^2`.

use crate::{Error, spend};
use mainsheet_css::Meter;
use mainsheet_epub_syntax::{Node, NodeId, Tree};

/// Units of work for an element or a text of a formula, and for each byte that it says: that is copied once for each of those around it.
const NODE_WORK: u64 = 60;
const BYTE_WORK: u64 = 2;

fn pay(text: &str, meter: &mut Meter) -> Result<(), Error> {
    let count = u64::try_from(text.len()).unwrap_or(u64::MAX);
    spend(meter, count.saturating_mul(BYTE_WORK).saturating_add(NODE_WORK))
}

/// What a formula says, in one row.
///
/// # Errors
/// When the work is used up.
pub(crate) fn row(tree: &Tree, node: NodeId, meter: &mut Meter) -> Result<String, Error> {
    let mut out = String::new();
    write(tree, node, &mut out, meter)?;
    Ok(out)
}

/// One part of a formula, in brackets if it is more than one sign.
fn part(
    tree: &Tree,
    node: Option<NodeId>,
    out: &mut String,
    meter: &mut Meter,
) -> Result<(), Error> {
    let Some(node) = node else { return Ok(()) };
    let mut own = String::new();
    write(tree, node, &mut own, meter)?;
    pay(&own, meter)?;
    let own = own.trim();
    let is_whole = own.chars().all(char::is_alphanumeric) || own.chars().nth(1).is_none();
    if is_whole {
        out.push_str(own);
    } else {
        out.push('(');
        out.push_str(own);
        out.push(')');
    }
    Ok(())
}

/// (As deep as a chapter may be; its text once, and brackets.)
fn write(tree: &Tree, node: NodeId, out: &mut String, meter: &mut Meter) -> Result<(), Error> {
    let name = match tree.get(node) {
        Some(Node::Text(text)) => {
            pay(text, meter)?;
            let mut words = text.split_ascii_whitespace();
            out.extend(words.next());
            words.for_each(|word| {
                out.push(' ');
                out.push_str(word);
            });
            return Ok(());
        }
        Some(Node::Element(_, name)) => name,
        None => return Ok(()),
    };
    spend(meter, NODE_WORK)?;
    let is_element = |node: &NodeId| matches!(tree.get(*node), Some(Node::Element(..)));
    let mut parts = tree.children(node).filter(is_element);
    let mut parted = |signs: &[&str], meter: &mut Meter| -> Result<(), Error> {
        part(tree, parts.next(), out, meter)?;
        for sign in signs {
            if let Some(next) = parts.next() {
                out.push_str(sign);
                part(tree, Some(next), out, meter)?;
            }
        }
        Ok(())
    };
    match name {
        "mfrac" => parted(&["/"], meter)?,
        "msup" | "mover" => parted(&["^"], meter)?,
        "msub" | "munder" => parted(&["_"], meter)?,
        "msubsup" | "munderover" => parted(&["_", "^"], meter)?,
        "msqrt" => {
            out.push('\u{221A}');
            let mut own = String::new();
            for child in tree.children(node) {
                write(tree, child, &mut own, meter)?;
            }
            pay(&own, meter)?;
            out.push('(');
            out.push_str(&own);
            out.push(')');
        }
        "mroot" => {
            let (base, index) = (parts.next(), parts.next());
            part(tree, base, out, meter)?;
            out.push_str("^(1/");
            part(tree, index, out, meter)?;
            out.push(')');
        }
        // What is said beside it for programs, and rooms without anything.
        "annotation" | "annotation-xml" | "mspace" | "mphantom" => {}
        "mtable" => {
            out.push('[');
            for (i, row) in parts.enumerate() {
                out.push_str(if i == 0 { "" } else { "; " });
                write(tree, row, out, meter)?;
            }
            out.push(']');
        }
        "mtr" | "mlabeledtr" => {
            for (i, cell) in parts.enumerate() {
                out.push_str(if i == 0 { "" } else { ", " });
                write(tree, cell, out, meter)?;
            }
        }
        "mo" => {
            let mut own = String::new();
            for child in tree.children(node) {
                write(tree, child, &mut own, meter)?;
            }
            pay(&own, meter)?;
            // Signs between two things have room.
            let is_between = matches!(
                own.as_str(),
                "=" | "+" | "\u{2212}" | "-" | "<" | ">" | "\u{2264}" | "\u{2265}"
            );
            out.push_str(if is_between { " " } else { "" });
            out.push_str(&own);
            out.push_str(if is_between { " " } else { "" });
        }
        _ => {
            for child in tree.children(node) {
                write(tree, child, out, meter)?;
            }
        }
    }
    Ok(())
}
