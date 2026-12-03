-- Map KnowStar Callout* custom-style divs to Typst #ks_callout(...) blocks.
local CALLOUT_MAP = {
  CalloutNote = "note",
  CalloutTip = "tip",
  CalloutImportant = "important",
  CalloutWarning = "warning",
  CalloutCaution = "caution",
}

function Div(el)
  local style = el.attributes["custom-style"]
  if style == nil then
    return nil
  end
  local kind = CALLOUT_MAP[style]
  if kind == nil then
    return nil
  end

  local out = {
    pandoc.RawBlock("typst", '#ks_callout(kind: "' .. kind .. '")['),
  }
  for _, block in ipairs(el.content) do
    table.insert(out, block)
  end
  table.insert(out, pandoc.RawBlock("typst", "]"))
  return out
end
