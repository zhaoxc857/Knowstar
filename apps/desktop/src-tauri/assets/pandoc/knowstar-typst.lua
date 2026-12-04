-- Map KnowStar Callout* custom-style divs to Typst #ks_callout(...) blocks.
local CALLOUT_MAP = {
  CalloutNote = "note",
  CalloutTip = "tip",
  CalloutImportant = "important",
  CalloutWarning = "warning",
  CalloutCaution = "caution",
}

local TYPST_DATA_PREFIXES = {
  "data:image/png",
  "data:image/jpeg",
  "data:image/jpg",
  "data:image/gif",
  "data:image/webp",
}

local function is_typst_safe_data_uri(lower)
  for _, prefix in ipairs(TYPST_DATA_PREFIXES) do
    if lower:sub(1, #prefix) == prefix then
      local next_ch = lower:sub(#prefix + 1, #prefix + 1)
      if next_ch == ";" or next_ch == "," then
        return true
      end
    end
  end
  return false
end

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

-- Degrade any reference-style or unvalidated non-local/unsupported image destinations
-- before Typst compilation so they cannot fail with network/file/format errors.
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
  if is_typst_safe_data_uri(lower) then
    return nil
  end
  io.stderr:write("[WARNING] asset_skipped\n")
  local alt = pandoc.utils.stringify(el.caption)
  if alt == "" then
    return {}
  end
  return pandoc.Str("[" .. alt .. "]")
end
