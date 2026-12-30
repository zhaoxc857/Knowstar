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

-- Keep page control and writing lines separate from any user-supplied text.
function Header(el)
  if el.classes:includes("ks-answer-key") then
    table.insert(el.content, 1, pandoc.RawInline("openxml", '<w:r><w:br w:type="page"/></w:r>'))
    return el
  end
end

function Div(el)
  if el.classes:includes("ks-exercise") then
    local lines = el.classes:includes("ks-extended") and 5 or 2
    local borders = '<w:pBdr><w:bottom w:val="single" w:sz="4" w:color="BFC5CE"/><w:between w:val="single" w:sz="4" w:color="BFC5CE"/></w:pBdr>'
    local rule = '<w:p><w:pPr>' .. borders .. '<w:spacing w:line="500" w:lineRule="exact"/></w:pPr></w:p>'
    table.insert(el.content, pandoc.RawBlock("openxml", rule:rep(lines)))
    return el
  end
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
