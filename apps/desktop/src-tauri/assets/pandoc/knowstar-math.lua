-- Only normalize Math nodes destined for Pandoc's Word and Typst writers.
-- The native XeLaTeX path retains the partial table rules.
function Math(el)
  if el.text:match("^%s*\\surd%s*$") then
    -- A lone surd would otherwise be read as an incomplete radical.
    el.text = "√"
    return el
  end
  if el.text:find("\\begin{array}", 1, true) then
    -- A single unsupported \cline would turn the entire matrix into text.
    el.text = el.text:gsub("\\cline{[1-9]%d?%-[1-9]%d?}", " ")
    return el
  end
end
