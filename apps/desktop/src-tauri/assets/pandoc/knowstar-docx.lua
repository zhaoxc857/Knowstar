-- Block outbound HTTP(S), unvalidated data: URIs, raw HTML <img>, and any non-staged
-- Image destinations in Pandoc DOCX export so reference-style links or HTML bypasses
-- cannot trigger SSRF, local file exfiltration, or unvalidated payload embedding.
function Image(el)
  local src = el.src or ""
  local is_staged_asset = src:match("^assets/[^/%.][^/]*$") ~= nil and not src:find("..", 1, true)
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
