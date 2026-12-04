-- Block outbound HTTP(S) / non-staged Image destinations in Pandoc DOCX export
-- so reference-style links like `![alt][ref]` cannot trigger SSRF or remote fetches.
function Image(el)
  local src = el.src or ""
  local lower = string.lower(src)
  local is_staged_asset = src:match("^assets/[^/%.][^/]*$") ~= nil and not src:find("..", 1, true)
  local is_safe_data = lower:match("^data:image/") ~= nil
  if is_staged_asset or is_safe_data then
    return nil
  end
  io.stderr:write("[WARNING] asset_skipped\n")
  local alt = pandoc.utils.stringify(el.caption)
  if alt == "" then
    return {}
  end
  return pandoc.Str("[" .. alt .. "]")
end
