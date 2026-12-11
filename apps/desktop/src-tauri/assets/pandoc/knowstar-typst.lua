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

-- Degrade any reference-style, raw data: URI, or unvalidated non-staged image destinations
-- before Typst compilation so only Rust-validated staged files under assets/ are rendered.
function Image(el)
  local src = el.src or ""
  local lower = string.lower(src)
  local is_staged_asset = src:match("^assets/[^/%.][^/]*$") ~= nil
    and not src:find("..", 1, true)
    and not lower:match("%.bmp$")
    and not lower:match("%.tiff?$")
  if is_staged_asset then
    local f = io.open(src, "rb")
    if f ~= nil then
      f:close()
      return nil
    end
  end
  io.stderr:write("[WARNING] asset_skipped\n")
  local alt = pandoc.utils.stringify(el.caption)
  if alt == "" then
    return {}
  end
  return pandoc.Str("[" .. alt .. "]")
end

function RawInline(el)
  if el.format:match("html") and string.lower(el.text):find("<img[%s/>]") then
    io.stderr:write("[WARNING] asset_skipped\n")
    return {}
  end
  return nil
end

function RawBlock(el)
  if el.format:match("html") and string.lower(el.text):find("<img[%s/>]") then
    io.stderr:write("[WARNING] asset_skipped\n")
    return {}
  end
  return nil
end
