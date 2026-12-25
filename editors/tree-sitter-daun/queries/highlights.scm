; 뒤에 쓴 규칙이 앞의 규칙보다 우선한다.

(comment) @comment
(string) @string
(escape) @string.escape
(number) @number
(boolean) @boolean
(null) @constant.builtin

["[" "]" "{" "}" "(" ")"] @punctuation.bracket
[":" "|" ";" "->"] @punctuation.delimiter
(operator) @operator
(spread) @operator
(mark) @operator

(document_separator "---" @punctuation.special)
(label) @label

; 키
(key name: (identifier) @property)
(key name: (string) @property)
(top_key name: (identifier) @property)
(top_key name: (string) @property)

; 참조
(variable (identifier) @variable)
(variable (property) @property)
(reference ["@@"] @punctuation.special)
(reference) @variable.special
(reference (property) @variable.special)
(reference (index) @number)
(reference (label) @label)
; 앱이 넣는 값은 문서의 키나 참조와 다른 색으로 보인다
(placeholder) @constant
(placeholder (identifier) @constant)
(placeholder (property) @constant)

((variable (identifier) @variable.special)
  (#eq? @variable.special "self"))
((variable (identifier) @keyword.operator)
  (#any-of? @keyword.operator "and" "or" "not"))

; 식의 머리
(call function: (identifier) @function)
(call function: (reference) @function)
(call function: (reference (property) @function))
((call function: (identifier) @function.builtin)
  (#any-of? @function.builtin
    "div" "mod" "floor" "ceil" "round" "min" "max" "abs" "len" "range" "keys" "get" "concat"
    "merge" "fmt" "map" "filter" "fold" "flatmap" "int" "float" "bool" "str" "calc"))
((call function: (identifier) @keyword)
  (#any-of? @keyword "let" "if" "when" "for" "default" "fn" "import"))
((call function: (identifier) @_head (variable (identifier) @keyword))
  (#eq? @_head "for")
  (#any-of? @keyword "in" "where"))
((call function: (identifier) @_head . (list (variable (identifier) @variable.parameter)))
  (#eq? @_head "fn"))

; match
(match "match" @keyword)
(match "?" @operator)
((match (variable (identifier) @keyword))
  (#eq? @keyword "else"))
((match (variable (identifier) @type.builtin))
  (#any-of? @type.builtin "int" "float" "bool" "str" "list" "map"))

; `$$` 블록
(schema_name "$$" @punctuation.special)
(schema_name (identifier) @type)
(schema_key name: (key_path (identifier) @property))
(schema_key name: (key_path (string) @property))
(schema_key name: (key_path (property) @property))
(schema_key "?" @operator)
(computed_key (identifier) @function)
((computed_key (identifier) @function.builtin)
  (#any-of? @function.builtin "fmt" "concat" "str"))
(basic_type) @type.builtin
(nullable) @operator
(nothing) @keyword
(function_type "fn" @keyword)
(condition keyword: _ @keyword)
(loop ["for" "in" "where"] @keyword)
(loop variable: (identifier) @variable)
(merge "merge" @keyword)
(import "import" @keyword)
