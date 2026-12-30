-- KnowStar Pandoc -> Typst Lua filter:
-- 1. Map Callout* custom-style divs to minimalist #ks_callout(...) blocks.
-- 2. Compute content-weighted column widths & default left alignment for tables
--    so short columns (e.g. page numbers, index) never steal space from formulas/prose,
--    and prose cells never inherit center alignment from Pandoc's align(center) wrapper.
-- 3. Degrade any unvalidated / non-staged images before Typst compilation.

local CALLOUT_MAP = {
  CalloutNote = "note",
  CalloutTip = "tip",
  CalloutImportant = "important",
  CalloutWarning = "warning",
  CalloutCaution = "caution",
}

function Header(el)
  if el.classes:includes("ks-answer-key") then
    return { pandoc.RawBlock("typst", "#pagebreak(weak: true)"), el }
  end
end

function Div(el)
  local style = el.attributes["custom-style"]
  local kind = CALLOUT_MAP[style]
  local start
  if el.classes:includes("ks-source") then
    start = "#ks_source["
  elseif el.classes:includes("ks-exercise") then
    local lines = el.classes:includes("ks-extended") and 5 or 2
    start = '#ks_callout(lines: ' .. lines .. ')['
  elseif kind then
    start = '#ks_callout(kind: "' .. kind .. '")['
  else
    return nil
  end

  local out = { pandoc.RawBlock("typst", start) }
  for _, block in ipairs(el.content) do
    table.insert(out, block)
  end
  table.insert(out, pandoc.RawBlock("typst", "]"))
  return out
end

local function visual_width(str)
  if not str or str == "" then
    return 0
  end
  local width = 0.0
  local i = 1
  local len = #str
  while i <= len do
    local b = string.byte(str, i)
    if b < 128 then
      if b ~= 10 and b ~= 13 then
        width = width + 1.0
      end
      i = i + 1
    elseif b >= 240 then
      width = width + 1.9
      i = i + 4
    elseif b >= 224 then
      width = width + 1.85
      i = i + 3
    elseif b >= 192 then
      width = width + 1.2
      i = i + 2
    else
      i = i + 1
    end
  end
  return width
end

local function visual_math_width(tex)
  if not tex or tex == "" then
    return 0
  end
  -- Approximate rendered horizontal width of LaTeX math (fractions stack vertically,
  -- and command names like \displaystyle / \left / \mathrm take far fewer visual columns).
  local s = tex
  s = s:gsub("\\left%s*", "")
  s = s:gsub("\\right%s*", "")
  s = s:gsub("\\displaystyle%s*", "")
  s = s:gsub("\\textstyle%s*", "")
  s = s:gsub("\\d?frac%s*(%b{})%s*(%b{})", function(num, den)
    local nw = visual_width(num)
    local dw = visual_width(den)
    return string.rep("x", math.ceil(math.max(nw, dw) * 0.72))
  end)
  s = s:gsub("\\[a-zA-Z]+", "xx")
  s = s:gsub("[{}^_]", "")
  return visual_width(s) * 0.85
end

local function cell_visual_width(cell)
  local total = 0.0
  local filter = {
    Str = function(el)
      total = total + visual_width(el.text)
    end,
    Code = function(el)
      total = total + visual_width(el.text) * 1.05
    end,
    Math = function(el)
      total = total + visual_math_width(el.text)
    end,
    Space = function()
      total = total + 0.8
    end,
    SoftBreak = function()
      total = total + 0.8
    end,
  }
  for _, blk in ipairs(cell.contents) do
    pandoc.walk_block(blk, filter)
  end
  if total <= 0 then
    total = visual_width(pandoc.utils.stringify(cell.contents))
  end
  return total
end

local function clamp(val, lo, hi)
  if val < lo then
    return lo
  elseif val > hi then
    return hi
  end
  return val
end

local function percentile(values, p)
  local n = #values
  if n == 0 then
    return 0
  end
  table.sort(values)
  local idx = math.ceil(n * p)
  if idx < 1 then
    idx = 1
  elseif idx > n then
    idx = n
  end
  return values[idx]
end

function Table(el)
  local ncols = #el.colspecs
  if ncols < 1 then
    return nil
  end

  -- Replace AlignDefault with AlignLeft so Typst cells never inherit center alignment
  -- from Pandoc's surrounding align(center)[#table(...)].
  for c = 1, ncols do
    local align = el.colspecs[c][1]
    if align == pandoc.AlignDefault or align == "AlignDefault" then
      el.colspecs[c][1] = pandoc.AlignLeft
    end
  end

  if ncols < 2 then
    return el
  end

  local header_max = {}
  local body_samples = {}
  for c = 1, ncols do
    header_max[c] = 3.0
    body_samples[c] = {}
  end

  local function collect_row(row, is_header)
    local col = 1
    for _, cell in ipairs(row.cells) do
      local span = cell.col_span or 1
      if span == 1 and col <= ncols then
        local w = clamp(cell_visual_width(cell), 2.5, 64.0)
        if is_header then
          if w > header_max[col] then
            header_max[col] = w
          end
        else
          table.insert(body_samples[col], w)
        end
      end
      col = col + span
    end
  end

  if el.head and el.head.rows then
    for _, row in ipairs(el.head.rows) do
      collect_row(row, true)
    end
  end
  if el.bodies then
    for _, body in ipairs(el.bodies) do
      if body.head then
        for _, row in ipairs(body.head) do
          collect_row(row, true)
        end
      end
      if body.body then
        for _, row in ipairs(body.body) do
          collect_row(row, false)
        end
      end
    end
  end

  local raw_scores = {}
  local total_score = 0.0
  for c = 1, ncols do
    local body_w = #body_samples[c] <= 4
      and percentile(body_samples[c], 1.0)
      or percentile(body_samples[c], 0.85)
    local eff = math.max(header_max[c] * 1.12, body_w)
    local score = eff ^ 0.72
    raw_scores[c] = score
    total_score = total_score + score
  end

  if total_score <= 0 then
    return el
  end

  local min_w = math.min(0.075, 0.72 / ncols)
  local max_w = math.max(0.56, 1.4 / ncols)
  local widths = {}
  local sum_w = 0.0
  for c = 1, ncols do
    widths[c] = clamp(raw_scores[c] / total_score, min_w, max_w)
    sum_w = sum_w + widths[c]
  end

  for c = 1, ncols do
    el.colspecs[c][2] = widths[c] / sum_w
  end

  return el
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
