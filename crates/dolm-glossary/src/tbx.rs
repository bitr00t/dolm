//! The TBX reader: the few elements a term base export needs, in TBX 2
//! (`martif`, `termEntry`, `langSet`, `tig`) and TBX 3 (`tbx`,
//! `conceptEntry`, `langSec`, `termSec`) spelling.

use roxmltree::{Document, Node, ParsingOptions};

use crate::{Entry, Glossary, GlossaryError, lang_of};

const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

pub(crate) fn parse(text: &str) -> Result<Glossary, GlossaryError> {
    // TBX 2 files often start with a DOCTYPE. roxmltree reads the internal
    // part and never loads an external one.
    let options = ParsingOptions {
        allow_dtd: true,
        ..ParsingOptions::default()
    };
    let doc = Document::parse_with_options(text, options)
        .map_err(|e| GlossaryError::Xml(e.to_string()))?;
    let mut glossary = Glossary::default();
    let mut found = false;
    for entry in doc
        .descendants()
        .filter(|n| is(n, &["termEntry", "conceptEntry"]))
    {
        found = true;
        let (mut de, mut en) = (Vec::new(), Vec::new());
        for lang_set in entry.children().filter(|n| is(n, &["langSet", "langSec"])) {
            let lang = lang_set
                .attribute((XML_NS, "lang"))
                .or_else(|| lang_set.attribute("lang"))
                .and_then(lang_of);
            let terms = match lang {
                Some(dolm_core::Lang::De) => &mut de,
                Some(dolm_core::Lang::En) => &mut en,
                None => continue,
            };
            for holder in lang_set
                .children()
                .filter(|n| is(n, &["tig", "ntig", "termSec"]))
            {
                let Some(term) = holder.descendants().find(|n| is(n, &["term"])) else {
                    continue;
                };
                let term: String = term
                    .descendants()
                    .filter(|n| n.is_text())
                    .filter_map(|n| n.text())
                    .collect();
                match status(holder).as_deref() {
                    Some("deprecated" | "superseded") => {}
                    Some("preferred") => terms.insert(0, term),
                    _ => terms.push(term),
                }
            }
        }
        let line = doc.text_pos_at(entry.range().start).row as usize;
        match Entry::new(de, en) {
            Some(entry) => glossary.entries.push(Entry { line, ..entry }),
            None => glossary.skipped += 1,
        }
    }
    if !found {
        return Err(GlossaryError::NoEntries);
    }
    Ok(glossary)
}

fn is(node: &Node<'_, '_>, names: &[&str]) -> bool {
    node.is_element() && names.contains(&node.tag_name().name())
}

/// `preferred`, `admitted`, `deprecated` or `superseded`, from a term's
/// administrative status note, if it has one.
fn status(holder: Node<'_, '_>) -> Option<String> {
    let note = holder
        .descendants()
        .find(|n| is(n, &["termNote"]) && n.attribute("type") == Some("administrativeStatus"))?;
    let value: String = note.descendants().filter_map(|n| n.text()).collect();
    let value = value.trim().to_ascii_lowercase();
    ["preferred", "admitted", "deprecated", "superseded"]
        .into_iter()
        .find(|s| value.starts_with(s))
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use dolm_core::Lang;

    use super::*;

    const TBX2: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE martif SYSTEM "TBXcoreStructV02.dtd">
<martif type="TBX" xml:lang="en">
  <text><body>
    <termEntry id="c1">
      <descrip type="subjectField">leases</descrip>
      <langSet xml:lang="de-DE">
        <tig><term>Mietvertrag</term></tig>
        <tig>
          <term>Mietkontrakt</term>
          <termNote type="administrativeStatus">deprecatedTerm-admn-sts</termNote>
        </tig>
      </langSet>
      <langSet xml:lang="en-GB">
        <tig><term>tenancy agreement</term></tig>
        <ntig>
          <termGrp>
            <term>lease</term>
            <termNote type="administrativeStatus">preferredTerm-admn-sts</termNote>
          </termGrp>
        </ntig>
      </langSet>
    </termEntry>
    <termEntry id="c2">
      <langSet xml:lang="fr"><tig><term>loyer</term></tig></langSet>
      <langSet xml:lang="de"><tig><term>Miete</term></tig></langSet>
    </termEntry>
  </body></text>
</martif>"#;

    #[test]
    fn reads_tbx_2() {
        let g = parse(TBX2).unwrap();
        assert_eq!(g.len(), 1);
        assert_eq!(g.skipped(), 1);
        let e = &g.entries()[0];
        assert_eq!(e.terms(Lang::De), ["Mietvertrag"]);
        assert_eq!(e.terms(Lang::En), ["lease", "tenancy agreement"]);
        assert_eq!(e.line(), 5);
    }

    #[test]
    fn reads_tbx_3() {
        let text = r#"<tbx style="dca" type="TBX-Basic" xml:lang="en" xmlns="urn:iso:std:iso:30042:ed-2">
  <text><body>
    <conceptEntry id="1">
      <langSec xml:lang="en"><termSec><term>notice period</term></termSec></langSec>
      <langSec xml:lang="de"><termSec><term>Kündigungs<hi>frist</hi></term></termSec></langSec>
    </conceptEntry>
  </body></text>
</tbx>"#;
        let g = parse(text).unwrap();
        assert_eq!(g.entries()[0].terms(Lang::De), ["Kündigungsfrist"]);
        assert_eq!(g.entries()[0].preferred(Lang::En), "notice period");
    }

    #[test]
    fn refuses_what_isnt_a_term_base() {
        assert!(matches!(parse("<a><b></a>"), Err(GlossaryError::Xml(_))));
        assert!(matches!(parse("<html/>"), Err(GlossaryError::NoEntries)));
    }

    #[test]
    fn leaves_entities_from_elsewhere_alone() {
        // An external entity must not be fetched or read. roxmltree doesn't
        // resolve it, so the reference is an error, not a file read.
        let text = r#"<!DOCTYPE martif [<!ENTITY x SYSTEM "file:///etc/passwd">]>
<martif><text><body><termEntry>
<langSet xml:lang="de"><tig><term>&x;</term></tig></langSet>
<langSet xml:lang="en"><tig><term>x</term></tig></langSet>
</termEntry></body></text></martif>"#;
        match parse(text) {
            Err(GlossaryError::Xml(_)) => {}
            Ok(g) => assert!(
                g.entries()
                    .iter()
                    .all(|e| !e.preferred(Lang::De).contains("root"))
            ),
            Err(e) => panic!("{e}"),
        }
    }
}
