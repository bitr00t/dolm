//! The CSV reader. Small enough to write here rather than pull in a crate:
//! one header, a separator to guess, RFC 4180 quotes, and lines that start
//! with `#` left out, before the header too.

use dolm_core::Lang;

use crate::{Entry, Glossary, GlossaryError, lang_of};

pub(crate) fn parse(text: &str) -> Result<Glossary, GlossaryError> {
    let header = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .unwrap_or("");
    let sep = [',', ';', '\t']
        .into_iter()
        .max_by_key(|&c| header.matches(c).count())
        .filter(|&c| header.contains(c))
        .ok_or(GlossaryError::Header)?;
    let mut records = records(text, sep)?
        .into_iter()
        .filter(|(_, record)| record.iter().any(|c| !c.trim().is_empty()));
    let (_, header) = records.next().ok_or(GlossaryError::Header)?;
    let column = |lang: Lang| header.iter().position(|c| lang_of(c) == Some(lang));
    let (Some(de), Some(en)) = (column(Lang::De), column(Lang::En)) else {
        return Err(GlossaryError::Header);
    };

    let mut glossary = Glossary::default();
    for (line, record) in records {
        let terms = |i: usize| -> Vec<String> {
            record
                .get(i)
                .map(|cell| cell.split('|').map(str::to_owned).collect())
                .unwrap_or_default()
        };
        match Entry::new(terms(de), terms(en)) {
            Some(entry) => glossary.entries.push(Entry { line, ..entry }),
            None => glossary.skipped += 1,
        }
    }
    Ok(glossary)
}

/// The records of `text`, each a list of cells with the line it starts on.
/// A quoted cell may span lines. A comment line gives no record, so a quote
/// mark in it can't open a cell.
fn records(text: &str, sep: char) -> Result<Vec<(usize, Vec<String>)>, GlossaryError> {
    let mut out = Vec::new();
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut line = 1;
    let mut start = 1;
    let mut quoted = false;
    let mut quote_line = 0;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    cell.push('"');
                }
                '"' => quoted = false,
                '\n' => {
                    line += 1;
                    cell.push('\n');
                }
                _ => cell.push(c),
            }
            continue;
        }
        match c {
            '#' if cells.is_empty() && cell.trim().is_empty() => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
                cell.clear();
                line += 1;
                start = line;
            }
            '"' if cell.trim().is_empty() => {
                cell.clear();
                quoted = true;
                quote_line = line;
            }
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' => {
                cells.push(std::mem::take(&mut cell));
                out.push((start, std::mem::take(&mut cells)));
                line += 1;
                start = line;
            }
            c if c == sep => cells.push(std::mem::take(&mut cell)),
            _ => cell.push(c),
        }
    }
    if quoted {
        return Err(GlossaryError::Quote(quote_line));
    }
    if !cell.is_empty() || !cells.is_empty() {
        cells.push(cell);
        out.push((start, cells));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terms(g: &Glossary, i: usize, lang: Lang) -> Vec<&str> {
        g.entries()[i]
            .terms(lang)
            .iter()
            .map(String::as_str)
            .collect()
    }

    #[test]
    fn reads_columns_by_name_in_any_order() {
        let g = parse("note,EN,De\nfrom the lease,notice period,Kündigungsfrist\n").unwrap();
        assert_eq!(g.len(), 1);
        assert_eq!(terms(&g, 0, Lang::De), ["Kündigungsfrist"]);
        assert_eq!(terms(&g, 0, Lang::En), ["notice period"]);
    }

    #[test]
    fn guesses_the_separator_from_the_header() {
        for text in [
            "de;en\nMieter;tenant\n",
            "de\ten\nMieter\ttenant\n",
            "de,en\r\nMieter,tenant\r\n",
        ] {
            let g = parse(text).unwrap();
            assert_eq!(terms(&g, 0, Lang::En), ["tenant"], "{text:?}");
        }
    }

    #[test]
    fn splits_variants_and_keeps_the_first_as_preferred() {
        let g = parse("de,en\nMieter | Mieterin,tenant|lessee\n").unwrap();
        assert_eq!(terms(&g, 0, Lang::De), ["Mieter", "Mieterin"]);
        assert_eq!(g.entries()[0].preferred(Lang::En), "tenant");
    }

    #[test]
    fn handles_quotes() {
        let g = parse(
            "de,en\n\"Vertrag, befristet\",\"fixed-term \"\"contract\"\"\"\n\"Zeile\neins\",two lines\n",
        )
        .unwrap();
        assert_eq!(terms(&g, 0, Lang::De), ["Vertrag, befristet"]);
        assert_eq!(terms(&g, 0, Lang::En), ["fixed-term \"contract\""]);
        assert_eq!(terms(&g, 1, Lang::De), ["Zeile eins"]);
        assert_eq!(g.entries()[1].line(), 3);
        assert!(matches!(
            parse("de,en\nMiete,\"rent\n"),
            Err(GlossaryError::Quote(2))
        ));
    }

    #[test]
    fn skips_comments_blanks_and_half_rows() {
        let g = parse("de,en\n# house style\n\n,,\nMiete,\nMiete,rent\n,tenant\nKaution,deposit")
            .unwrap();
        assert_eq!(g.len(), 2);
        assert_eq!(g.skipped(), 2);
        let lines: Vec<usize> = g.entries().iter().map(Entry::line).collect();
        assert_eq!(lines, [6, 8]);

        // Before the header too, and a quote mark in a comment is just text.
        let g = parse(
            "# the \"house\" terms; one per line\n\nde,en\n  # old: Miete,hire\nMiete,rent\n",
        )
        .unwrap();
        assert_eq!(g.len(), 1);
        assert_eq!(g.entries()[0].line(), 5);
    }

    #[test]
    fn needs_both_languages_in_the_header() {
        for text in [
            "",
            "de\nMiete\n",
            "source,target\nMiete,rent\n",
            "de,fr\nMiete,loyer\n",
        ] {
            assert!(
                matches!(parse(text), Err(GlossaryError::Header)),
                "{text:?}"
            );
        }
    }
}
