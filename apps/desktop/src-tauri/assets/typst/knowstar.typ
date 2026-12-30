// KnowStar Minimalist Academic Paper Typst Template (Typst 0.15+)

#let knowstar_doc(
  title: "",
  lang: "zh",
  body,
) = {
  let is_zh = lang.starts-with("zh")
  let doc_lang = if is_zh { "zh" } else { "en" }

  let body_font = (
    (name: "New Computer Modern", covers: "latin-in-cjk"),
    "Noto Serif SC",
    "Source Han Serif SC",
    "Songti SC",
    "SimSun",
    "NSimSun",
    "Noto Sans SC",
    "PingFang SC",
    "Microsoft YaHei",
    "Libertinus Serif",
  )

  let heading_font = if is_zh {
    (
      (name: "New Computer Modern", covers: "latin-in-cjk"),
      "Noto Sans SC",
      "Source Han Sans SC",
      "PingFang SC",
      "Hiragino Sans GB",
      "Microsoft YaHei",
      "SimHei",
      "Noto Serif SC",
    )
  } else {
    (
      "New Computer Modern",
      "Libertinus Serif",
      "Times New Roman",
      "Noto Serif SC",
    )
  }

  let mono_font = (
    "JetBrains Mono",
    "Cascadia Mono",
    "Consolas",
    "Menlo",
    "DejaVu Sans Mono",
    "Noto Sans SC",
    "Microsoft YaHei",
  )

  set document(title: title)

  set page(
    paper: "a4",
    margin: (x: 2.35cm, top: 2.5cm, bottom: 2.4cm),
    header-ascent: 28%,
    footer-descent: 28%,
    header: context {
      if counter(page).get().first() > 1 and title != "" {
        set text(
          font: body_font,
          size: 8pt,
          fill: rgb("#71717A"),
          style: if is_zh { "normal" } else { "italic" },
        )
        set par(justify: false)
        align(left, text(tracking: 0.01em, title))
        v(-6pt)
        line(length: 100%, stroke: 0.35pt + rgb("#D4D4D8"))
      }
    },
    footer: context {
      set text(font: body_font, size: 8.5pt, fill: rgb("#71717A"))
      align(center, counter(page).display("1 / 1", both: true))
    },
  )

  set text(
    font: body_font,
    size: 10.2pt,
    lang: doc_lang,
    fill: rgb("#18181B"),
    top-edge: "ascender",
    bottom-edge: "descender",
  )

  set par(
    leading: 0.78em,
    spacing: 0.9em,
    justify: true,
    linebreaks: "optimized",
  )

  // Math typography: authentic TeX Computer Modern Math with CJK fallback for \text{...}
  show math.equation: set text(
    font: ("New Computer Modern Math", "Cambria Math", "Noto Serif SC", "SimSun"),
  )
  show math.equation.where(block: true): set block(
    above: 1.05em,
    below: 1.05em,
    breakable: false,
  )

  // Headings: monochrome academic paper hierarchy, never orphaned at page bottom
  show heading: it => {
    set text(font: heading_font, fill: rgb("#111827"))
    set par(justify: false, leading: 0.55em)
    it
  }
  show heading: set block(sticky: true)

  show heading.where(level: 1): it => {
    v(1.25em, weak: true)
    block(
      width: 100%,
      breakable: false,
      sticky: true,
      below: 0.85em,
      {
        text(size: 16pt, weight: "bold", fill: rgb("#09090B"), it.body)
        v(4pt)
        line(length: 100%, stroke: 0.6pt + rgb("#27272A"))
      },
    )
  }

  show heading.where(level: 2): it => {
    v(1.3em, weak: true)
    block(
      breakable: false,
      sticky: true,
      below: 0.55em,
      text(size: 12.5pt, weight: "bold", fill: rgb("#18181B"), it.body),
    )
  }

  show heading.where(level: 3): it => {
    v(1.0em, weak: true)
    block(
      breakable: false,
      sticky: true,
      below: 0.4em,
      text(size: 11pt, weight: "bold", fill: rgb("#27272A"), it.body),
    )
  }

  show heading.where(level: 4): it => {
    v(0.85em, weak: true)
    block(
      breakable: false,
      sticky: true,
      below: 0.3em,
      text(size: 10.2pt, weight: "bold", fill: rgb("#3F3F46"), it.body),
    )
  }

  // Lists: balanced academic spacing
  set list(
    indent: 1.0em,
    body-indent: 0.5em,
    spacing: 0.52em,
    marker: ([•], [◦], [▪]),
  )
  set enum(
    indent: 1.0em,
    body-indent: 0.5em,
    spacing: 0.52em,
  )

  // Blockquotes: minimalist vertical hairline
  show quote.where(block: true): it => block(
    width: 100%,
    inset: (left: 10pt, right: 4pt, y: 2pt),
    stroke: (left: 1.3pt + rgb("#A1A1AA")),
    above: 0.9em,
    below: 0.9em,
    breakable: true,
    text(fill: rgb("#3F3F46"), it.body),
  )

  // Inline code & code blocks: crisp editorial monospace
  show raw.where(block: false): it => box(
    fill: rgb("#F4F4F5"),
    inset: (x: 2.5pt, y: 0pt),
    outset: (y: 1.8pt),
    radius: 1.5pt,
    text(font: mono_font, size: 0.88em, fill: rgb("#18181B"), it),
  )

  show raw.where(block: true): it => block(
    width: 100%,
    fill: rgb("#FAFAFA"),
    stroke: 0.45pt + rgb("#D4D4D8"),
    inset: (x: 9pt, y: 7.5pt),
    radius: 1.5pt,
    above: 0.9em,
    below: 0.9em,
    breakable: true,
    {
      set par(leading: 0.62em, justify: false)
      text(font: mono_font, size: 8.5pt, fill: rgb("#18181B"), it)
    },
  )

  // Tables: Academic booktabs (three-line style) with full multi-page breakability
  show figure.where(kind: table): set block(
    breakable: true,
    above: 1.15em,
    below: 1.25em,
  )
  show figure.where(kind: table): set align(left)

  set table(
    stroke: (_, y) => (
      top: if y == 0 { 1.0pt + rgb("#18181B") } else { none },
      bottom: if y == 0 { 0.55pt + rgb("#3F3F46") } else { 0.25pt + rgb("#E4E4E7") },
    ),
    inset: (x: 6pt, y: 5.5pt),
    fill: none,
  )
  set table.hline(stroke: 0.55pt + rgb("#3F3F46"))
  show table.cell.where(y: 0): strong

  show table: it => {
    let fields = it.fields()
    let children = fields.remove("children", default: ())
    if children.len() > 0 and children.last().func() == table.hline {
      set text(size: 9pt)
      set par(leading: 0.6em, justify: false)
      set align(left)
      it
    } else {
      table(..fields, ..children, table.hline(stroke: 1.0pt + rgb("#18181B")))
    }
  }

  // Figures & images (including rendered Mermaid diagrams):
  // Never upscale small images; proportionally cap both width and page-body height so tall diagrams never clip.
  show figure.where(kind: image): set block(
    breakable: false,
    above: 1.1em,
    below: 1.15em,
  )
  show figure.caption: it => {
    set text(size: 8.8pt, fill: rgb("#52525B"))
    set par(justify: false, leading: 0.55em)
    v(3pt)
    it
  }
  show image: it => layout(avail => {
    let natural = measure(it)
    let max-w = avail.width
    let max-h = 19.5cm
    if natural.width > 0pt and natural.height > 0pt {
      let ratio = calc.min(1.0, calc.min(max-w / natural.width, max-h / natural.height))
      if ratio < 0.999 {
        scale(ratio * 100%, reflow: true, it)
      } else {
        it
      }
    } else {
      it
    }
  })

  // Restrained academic link color
  show link: set text(fill: rgb("#2B4C7E"))

  body
}

// Keep each short source with its excerpt. Very long entries may still flow.
#let ks_source(body) = layout(region => {
  set text(size: 9pt, fill: rgb("#3F3F46"))
  set par(leading: 0.43em, justify: false)
  block(
    width: 100%,
    above: 0.6em, below: 0.6em,
    breakable: measure(body, width: region.width).height > 10cm,
    body,
  )
})

#let ks_callout(kind: "note", lines: 0, body) = {
  let palette = (
    note: (stroke: rgb("#3F3F46"), fill: rgb("#FAFAFA")),
    tip: (stroke: rgb("#2F6F5E"), fill: rgb("#F8FAF9")),
    important: (stroke: rgb("#334155"), fill: rgb("#F8FAFC")),
    warning: (stroke: rgb("#92400E"), fill: rgb("#FCFBF7")),
    caution: (stroke: rgb("#991B1B"), fill: rgb("#FCF8F8")),
  )
  let style = palette.at(kind, default: palette.note)
  let card(content, split) = block(
    width: 100%,
    fill: style.fill,
    stroke: (left: 1.8pt + style.stroke, rest: 0.35pt + rgb("#E4E4E7")),
    inset: (left: 10pt, right: 9pt, top: 7pt, bottom: 7pt),
    radius: 0pt,
    above: 0.95em,
    below: 0.95em,
    breakable: split,
    content,
  )
  if lines > 0 {
    layout(region => {
      let exercise = {
        body
        for _ in range(lines) {
          v(1.7em)
          line(length: 100%, stroke: 0.4pt + rgb("#BFC5CE"))
        }
      }
      card(exercise, measure(exercise, width: region.width - 20pt).height > 13cm)
    })
  } else {
    card(body, true)
  }
}
