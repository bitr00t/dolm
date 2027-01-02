# Glossaries

A glossary tells dolm which word a translation has to use for which: your
company says "client", not "customer", and "Auftraggeber", not "Kunde". dolm
reads it for every job and does three things with it:

1. **Prompt.** Hy-MT2 has a prompt for terms. Each chunk of text it
   translates goes out with the glossary terms that chunk uses, up to 32 of
   them. TranslateGemma has no such prompt, so it doesn't get this step.
2. **Check.** Every translation gets checked, whatever the model. If a
   paragraph's source uses a glossary term and its translation has none of
   the terms the entry allows, dolm flags it: `term-missing`. If one
   paragraph uses one accepted term and a later one another, say "NDA" and
   then "non-disclosure agreement", that's `term-inconsistent`.
3. **Pin.** On request, a paragraph that missed a term gets translated once
   more with that term pinned: the source word goes to the model as a
   placeholder, and the preferred target term takes its place afterwards.
   That works for every model, but the pinned term comes back exactly as the
   glossary writes it, in its base form, whatever the sentence around it
   needs. Read a pinned paragraph before you use it.

```powershell
# How many entries dolm reads from a file, and how many lines it skipped.
dolm glossary check terms.csv

# Translate with it. --pin-missed adds step 3.
dolm translate -m hy-mt2-7b-q4_k_m --from de --to en -i vertrag.md --glossary terms.csv --pin-missed
```

The app takes the file in its settings, under Glossary. It lists term flags
with the entry's terms, and a flagged paragraph gets a button that runs
step 3 for just that paragraph.

## Entries

An entry is one concept with its terms in both languages. Every entry works
in both directions: the same file serves German to English and English to
German. An entry can list more than one term per language. The first is the
preferred one, which Hy-MT2 gets in its prompt and which pinning puts in.
The check accepts all of them, so list only terms you're happy to see in a
translation.

Warnings name an entry by its line in the file, never by its terms. A term
base can be as confidential as the text it's for.

## CSV

```csv
# House terms. Lines that start with # are comments.
de,en,note
Kündigungsfrist,notice period,
Auftraggeber,client,never "customer"
Geheimhaltungsvereinbarung,non-disclosure agreement|NDA,
Geschäftsführerin|Geschäftsführer,managing director,
```

- The first line that isn't a comment names the columns. `de`, `German` or
  `Deutsch` holds the German terms; `en`, `English` or `Englisch` the
  English ones. Case doesn't matter, the order doesn't either, and other
  columns are ignored.
- The separator is whichever of comma, semicolon and tab that line uses most.
  A file Excel saved with German settings (semicolons) works as it is.
- Quotes work as in RFC 4180, so a term can hold the separator.
- `|` separates the terms of one language.
- Blank lines and comment lines are skipped. A line with no term in one of
  the languages is skipped too, and `dolm glossary check` counts those.
- The file has to be UTF-8. A byte order mark at the start is fine.

The extension decides the format: `.csv`, `.tsv` or `.txt` is CSV.

## TBX

`.tbx` and `.xml` files are read as TBX, the XML format term bases export
to. dolm reads a small part of it, in both the TBX 2 and the TBX 3
spelling:

- an entry is a `termEntry` or `conceptEntry`,
- its languages are `langSet` or `langSec` elements with `xml:lang` (`de`,
  `de-DE`, `de-AT`, `en-GB` and the like),
- each term is the `term` inside a `tig`, `ntig` or `termSec`.

A term whose `administrativeStatus` note says `deprecated` or `superseded`
is left out, and a `preferred` one moves to the front. Everything else, such
as definitions, subject fields and notes, is ignored. A DOCTYPE is fine;
dolm doesn't load external DTDs or entities.

## How terms are found

The rules are short so they're easy to predict.

- A term matches whole words. Case doesn't count, except in terms with a
  capital letter after the first, such as "GmbH", "NDA" or "iOS", which
  match only as written.
- Where a term has a space, the text may have any run of spaces, a line
  break or a hyphen: "data protection officer" finds "data-protection
  officer". A hyphen in the term has to be in the text too.
- German words of four letters or more may carry the ending `-e`, `-n`,
  `-en`, `-s`, `-es`, `-er`, `-em`, `-ern`, `-ns` or `-ens`: "des
  Mietvertrags", "den Mietern", "zweier Mahnungen". A word written in lower
  case, such as an adjective, may also swap its final `-e` for one of
  `-e`, `-en`, `-er`, `-em`, `-es`, so "fristlose Kündigung" finds
  "fristlosen Kündigung".
- English words of three letters or more may carry `-s`, `-es` or the
  possessive, and a final `-y` may turn into `-ies`: "parties".
- In a translation, a German term of one word also counts at the end of a
  longer word, because German glues nouns together. An entry for "Vertrag"
  is happy with "Mietvertrag". In the source it doesn't: an entry for
  "Frist" shouldn't fire on every "Kündigungsfrist". Put the compound in
  the glossary instead.
- Where two terms overlap, the longer match wins.

## What it misses

These are the known gaps. The lab's glossary sets keep two of them on
purpose, so the numbers show them.

- **Umlaut plurals.** "Mietverträge" isn't "Mietvertrag" plus an ending, so
  a German source that only has the plural goes unnoticed: no prompt, no
  check. Add the plural as a second term if it matters.
- **Irregular forms.** "Bücher" for "Buch", "children" for "child", strong
  verbs. Same fix.
- **Terms at the start of a compound.** In a translation, "Kaution" counts
  in "Mietkaution" but not in "Kautionsrückzahlung". In a source, neither.
- **Meaning.** The check looks for words. It can't tell whether the term is
  used in the right sense, and it can't tell a missing term from one the
  translation rightly left out, such as a pronoun that stands for it.
- **Pinned terms don't inflect.** A pinned "Kündigungsfrist" stays that, even
  where German wants "Kündigungsfristen".
- **Context and terms don't mix in Hy-MT2.** Its prompt takes terms or the
  text before the chunk, not both. A chunk with glossary terms goes without
  context.
