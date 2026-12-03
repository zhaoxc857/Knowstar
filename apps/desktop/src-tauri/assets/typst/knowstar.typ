// KnowStar Typst PDF Template (Typst 0.15+)

#let knowstar_doc(
  title: "",
  lang: "zh",
  body,
) = {
  let doc_lang = if lang.starts-with("zh") { "zh" } else { "en" }

  set document(title: title)
  set page(
    paper: "a4",
    margin: (x: 2cm, y: 2.2cm),
    header: context {
      if counter(page).get().first() > 1 and title != "" {
        set text(size: 8.5pt, fill: rgb("#64748B"))
        grid(
          columns: (1fr, auto),
          align(left, title),
          align(right, "KnowStar"),
        )
        v(4pt)
        line(length: 100%, stroke: 0.4pt + rgb("#E2E8F0"))
      }
    },
    footer: context {
      set text(size: 8.5pt, fill: rgb("#64748B"))
      line(length: 100%, stroke: 0.4pt + rgb("#E2E8F0"))
      v(4pt)
      grid(
        columns: (1fr, auto),
        align(left, "KnowStar"),
        align(right, counter(page).display("1 / 1", both: true)),
      )
    },
  )

  set text(
    font: (
      "Noto Sans SC",
      "Noto Serif SC",
      "PingFang SC",
      "Hiragino Sans GB",
      "Microsoft YaHei",
      "SimSun",
      "Noto Sans",
      "DejaVu Sans",
    ),
    size: 10.5pt,
    lang: doc_lang,
    fill: rgb("#0F172A"),
  )

  set par(
    leading: 0.72em,
    spacing: 0.85em,
    justify: false,
  )

  show heading.where(level: 1): it => {
    v(0.7em)
    set text(size: 18pt, weight: "bold", fill: rgb("#1E3A8A"))
    it
    v(0.3em)
  }

  show heading.where(level: 2): it => {
    v(0.55em)
    set text(size: 14pt, weight: "bold", fill: rgb("#1E293B"))
    it
    v(0.2em)
  }

  show heading.where(level: 3): it => {
    v(0.4em)
    set text(size: 11.5pt, weight: "bold", fill: rgb("#334155"))
    it
    v(0.15em)
  }

  show raw.where(block: false): box.with(
    fill: rgb("#F1F5F9"),
    inset: (x: 3pt, y: 0pt),
    outset: (y: 2.5pt),
    radius: 3pt,
  )

  show raw.where(block: true): it => block(
    width: 100%,
    fill: rgb("#F8FAFC"),
    stroke: 0.6pt + rgb("#E2E8F0"),
    inset: 10pt,
    radius: 4pt,
    breakable: true,
    text(
      font: ("JetBrains Mono", "Cascadia Mono", "Consolas", "Menlo", "DejaVu Sans Mono", "Noto Sans SC"),
      size: 9pt,
      it,
    ),
  )

  show table: set block(breakable: true)
  set table(
    stroke: 0.5pt + rgb("#CBD5E1"),
    inset: (x: 7pt, y: 5pt),
    fill: (_, y) => if y == 0 { rgb("#F1F5F9") } else { none },
  )

  show link: set text(fill: rgb("#2563EB"))

  body
}

#let ks_callout(kind: "note", body) = {
  let palette = (
    note: (stroke: rgb("#2563EB"), fill: rgb("#EFF6FF")),
    tip: (stroke: rgb("#059669"), fill: rgb("#ECFDF5")),
    important: (stroke: rgb("#7C3AED"), fill: rgb("#F5F3FF")),
    warning: (stroke: rgb("#D97706"), fill: rgb("#FFFBEB")),
    caution: (stroke: rgb("#DC2626"), fill: rgb("#FEF2F2")),
  )
  let style = palette.at(kind, default: palette.note)
  block(
    width: 100%,
    fill: style.fill,
    stroke: (left: 3pt + style.stroke, rest: 0.5pt + rgb("#E2E8F0")),
    inset: (x: 11pt, y: 8pt),
    radius: (right: 4pt),
    breakable: true,
    body,
  )
}
