/// <reference types="tree-sitter-cli/dsl" />
// 색칠용 문법. 들여쓰기 구조는 해석하지 않고 토큰과 괄호, 문서 구분, `$$` 블록만 구분한다.
// 정확한 문법 검사는 daun 크레이트의 파서가 한다.

const IDENT = /[A-Za-z_][A-Za-z0-9_]*/;

module.exports = grammar({
  name: "daun",

  // 줄 맨 앞에서 시작하는 항목의 앞자리 (폭 0). `$$` 블록이 여기서 끝난다.
  externals: ($) => [$._line_start, $._error_sentinel],

  extras: ($) => [/\s/, ",", $.comment],

  word: ($) => $.identifier,

  // `int?: …`(키)와 `int?`(타입)는 뒤의 `:` 까지 봐야 안다
  conflicts: ($) => [[$.key_path, $._type]],

  rules: {
    source: ($) =>
      repeat(choice($.document_separator, $._top_entry, $._item)),

    comment: () => token(/#[^\n]*/),

    document_separator: ($) =>
      seq("---", optional(field("label", alias(token.immediate(/[ \t]+[A-Za-z_][A-Za-z0-9_]*/), $.label)))),

    _top_entry: ($) =>
      seq(
        $._line_start,
        choice(
          $.schema_block,
          seq(optional(alias(choice("+", "=", "!"), $.mark)), alias($.key, $.top_key)),
          seq(alias("!", $.mark), $.variable),
          $.spread,
          $._value,
        ),
      ),

    // ── 데이터와 식 ──────────────────────────────────────

    _item: ($) => choice($.key, $.spread, $._value, $.operator),

    key: ($) =>
      prec(2, seq(field("name", choice($.identifier, $.string, $.group, $.call)), ":")),

    spread: () => "...",

    _value: ($) =>
      choice(
        $.reference,
        $.placeholder,
        $.variable,
        $.string,
        $.number,
        $.boolean,
        $.null,
        $.list,
        $.map,
        $.call,
        $.match,
        $.group,
      ),

    list: ($) => seq("[", repeat($._item), "]"),
    map: ($) => seq("{", repeat($._item), "}"),

    call: ($) =>
      prec(
        1,
        seq(
          "(",
          choice(
            seq(
              field("function", choice($.identifier, $.reference, $.operator)),
              choice($.key, $.spread, $._value),
            ),
            // 연산자를 함수로 넘기는 호출: (fold + 0 @xs)
            seq(
              field("function", alias(choice("map", "filter", "fold", "flatmap"), $.identifier)),
              choice($.operator, $._value),
            ),
          ),
          repeat($._item),
          ")",
        ),
      ),
    // 패턴은 색만 구분하면 되므로 값과 같은 토큰으로 읽는다
    match: ($) =>
      seq("(", "match", $._value, repeat(choice($._item, "->", "|", "?")), ")"),
    group: ($) => seq("(", repeat($._item), ")"),

    operator: () =>
      choice("==", "!=", "<=", ">=", "<", ">", "+", "-", "*", "/", "=", "!"),

    reference: ($) =>
      prec.right(
        choice(
          seq("@@", optional(seq(field("label", alias(token.immediate(IDENT), $.label)), repeat($._path)))),
          seq(token(/@\.*/), optional(seq($._segment, repeat($._path)))),
        ),
      ),
    placeholder: ($) =>
      prec.right(
        seq("$", optional(seq(field("name", alias(token.immediate(IDENT), $.identifier)), repeat($._path)))),
      ),
    variable: ($) => prec.right(seq($.identifier, repeat($._path))),

    _path: ($) => seq(token.immediate("."), $._segment),
    _segment: ($) =>
      choice(
        alias(token.immediate(IDENT), $.property),
        alias(token.immediate(/[0-9]+/), $.index),
        alias(token.immediate(/"[^"\n]*"/), $.property),
      ),

    string: ($) =>
      choice(
        token(/"""([^"]|"[^"]|""[^"])*"""/),
        seq(
          '"',
          repeat(choice(token.immediate(prec(1, /[^"\\\n]+/)), $.escape)),
          token.immediate('"'),
        ),
      ),
    escape: () => token.immediate(/\\(u\{[0-9A-Fa-f]+\}|[^\n])/),

    number: () => token(/-?[0-9]+(\.[0-9]+)?([eE][+-]?[0-9]+)?/),
    boolean: () => choice("true", "false"),
    null: () => "null",
    identifier: () => IDENT,

    // ── `$$` 블록 ───────────────────────────────────────

    schema_block: ($) =>
      prec.right(
        seq(
          field("name", $.schema_name),
          ":",
          repeat($._schema_item),
        ),
      ),
    schema_name: ($) =>
      seq("$$", optional(alias(token.immediate(IDENT), $.identifier))),

    _schema_item: ($) => choice($.schema_key, $.spread, $._type),

    schema_key: ($) =>
      prec(
        2,
        seq(
          field("name", choice($.key_path, $.placeholder, $.computed_key)),
          optional("?"),
          ":",
        ),
      ),
    key_path: ($) => prec.right(seq(choice($.identifier, alias($.basic_type, $.identifier), alias("fn", $.identifier), $.string), repeat($._path))),
    computed_key: ($) => seq("(", $.identifier, repeat($._item), ")"),

    _type: ($) =>
      choice(
        $.basic_type,
        $.function_type,
        $.string,
        $.number,
        $.boolean,
        $.null,
        $.type_map,
        $.type_list,
        $.type_group,
        $.condition,
        $.loop,
        $.merge,
        $.import,
        $.nothing,
        alias("?", $.nullable),
        "|",
      ),

    basic_type: () => choice("bool", "int", "float", "str", "list", "map"),
    nothing: () => "!",

    type_map: ($) => seq("{", repeat($._schema_item), "}"),
    type_list: ($) => seq("[", repeat($._type), "]"),
    type_group: ($) => prec(-1, seq("(", repeat($._type), ")")),

    function_type: ($) =>
      seq("fn", $.parameters, optional("->")),
    parameters: ($) =>
      seq(token.immediate("("), repeat(choice($._type, $.spread, ";")), ")"),

    condition: ($) =>
      seq("(", field("keyword", choice("if", "when")), $._value, repeat($._schema_item), ")"),
    loop: ($) =>
      seq(
        "(",
        "for",
        field("variable", $.identifier),
        "in",
        $._value,
        optional(seq("where", $._value)),
        repeat($._schema_item),
        ")",
      ),
    merge: ($) => seq("(", "merge", repeat($._schema_item), ")"),
    import: ($) => seq("(", "import", repeat($.string), ")"),
  },
});
