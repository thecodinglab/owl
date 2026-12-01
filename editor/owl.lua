-- Owl syntax highlighting for Neovim, all in one file.
--
--   :source editor/owl.lua
--
-- Sourcing it registers the `owl` filetype for *.owl, defines the syntax and
-- buffer options, and re-detects any .owl buffers that are already open. It is
-- safe to source again after editing.
--
-- Only standard highlight groups are linked, so the `system` colorscheme
-- colours it like everything else: keywords purple, functions blue, strings
-- green, numbers and constants amber, operators muted, punctuation dim.

vim.filetype.add({ extension = { owl = "owl" } })

local function define_syntax()
  vim.cmd([[
    syntax clear
    syntax case match

    " keywords (see `keyword` in src/lexer.rs)
    syntax keyword owlKeyword     let mut
    syntax keyword owlKeyword     fn nextgroup=owlFunctionDef skipwhite
    syntax keyword owlStatement   return break continue
    syntax keyword owlConditional if else
    syntax keyword owlRepeat      while
    syntax keyword owlWordOp      and or
    syntax keyword owlBoolean     true false
    syntax keyword owlNil         nil

    " numbers: `123` and `1.5`, no leading or trailing `.`
    syntax match owlNumber /\<\d\+\%(\.\d\+\)\=\>/

    " function names, where they are defined and where they are called
    syntax match owlFunctionDef  /\h\w*/ contained
    syntax match owlFunctionCall /\<\h\w*\ze\s*(/
    " builtins only count as builtins when called, `print` is a fine variable name
    syntax match owlBuiltin      /\<\%(print\|debug\)\ze\s*(/

    " operators; `&` borrows, so it is set apart from the arithmetic
    syntax match owlOperator  /[-+*\/%!=<>]=\=/
    syntax match owlBorrow    /&/
    syntax match owlDelimiter /[(){}\[\];,]/

    " strings may span lines; escapes are \t \n \r \\ \" \' \0
    syntax region owlString start=/"/ skip=/\\./ end=/"/ contains=owlEscape,owlEscapeError,@Spell
    syntax match  owlEscapeError /\\./ contained
    syntax match  owlEscape      /\\[tnr\\"'0]/ contained

    " comments last, so `//` and `/*` win over the `/` operator;
    " block comments nest
    syntax keyword owlTodo contained TODO FIXME XXX NOTE
    syntax match  owlLineComment  "//.*$" contains=owlTodo,@Spell
    syntax region owlBlockComment start="/\*" end="\*/" contains=owlBlockComment,owlTodo,@Spell extend fold

    syntax sync minlines=200

    highlight default link owlKeyword      Keyword
    highlight default link owlStatement    Statement
    highlight default link owlConditional  Conditional
    highlight default link owlRepeat       Repeat
    highlight default link owlWordOp       Keyword
    highlight default link owlBoolean      Boolean
    highlight default link owlNil          Constant
    highlight default link owlNumber       Number
    highlight default link owlFunctionDef  Function
    highlight default link owlFunctionCall Function
    highlight default link owlBuiltin      Function
    highlight default link owlOperator     Operator
    highlight default link owlBorrow       Special
    highlight default link owlDelimiter    Delimiter
    highlight default link owlString       String
    highlight default link owlEscape       SpecialChar
    highlight default link owlEscapeError  Error
    highlight default link owlTodo         Todo
    highlight default link owlLineComment  Comment
    highlight default link owlBlockComment Comment
  ]])
  vim.b.current_syntax = "owl"
end

local group = vim.api.nvim_create_augroup("owl", { clear = true })

vim.api.nvim_create_autocmd("Syntax", {
  group = group,
  pattern = "owl",
  callback = define_syntax,
})

vim.api.nvim_create_autocmd("FileType", {
  group = group,
  pattern = "owl",
  callback = function()
    local bo = vim.bo
    bo.commentstring = "// %s"
    bo.comments = "s1:/*,mb:*,ex:*/,://"
    bo.expandtab = true
    bo.shiftwidth = 2
    bo.tabstop = 2
    bo.autoindent = true
    bo.smartindent = true
    bo.cinwords = ""
    bo.iskeyword = "@,48-57,_,192-255"
    bo.suffixesadd = ".owl"
  end,
})

-- pick up .owl buffers that were opened before this file was sourced
for _, buf in ipairs(vim.api.nvim_list_bufs()) do
  if vim.api.nvim_buf_is_loaded(buf) and vim.api.nvim_buf_get_name(buf):match("%.owl$") then
    vim.api.nvim_buf_call(buf, function()
      vim.bo.filetype = "owl"
    end)
  end
end
