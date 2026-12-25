// 줄 맨 앞(0번째 칸)에서 시작하는 항목을 알린다. 최상위 키와 `$$` 블록의 경계를 구분하는 데 쓴다.
#include "tree_sitter/parser.h"

enum TokenType { LINE_START, ERROR_SENTINEL };

void *tree_sitter_daun_external_scanner_create(void) { return NULL; }
void tree_sitter_daun_external_scanner_destroy(void *payload) {}
unsigned tree_sitter_daun_external_scanner_serialize(void *payload, char *buffer) { return 0; }
void tree_sitter_daun_external_scanner_deserialize(void *payload, const char *buffer, unsigned length) {}

static bool starts_entry(int32_t c) {
  return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || c == '_' || c == '"' || c == '(' ||
         c == '$' || c == '.' || c == '+' || c == '=' || c == '!' || c == '@' || c == '[' ||
         c == '{';
}

bool tree_sitter_daun_external_scanner_scan(void *payload, TSLexer *lexer, const bool *valid_symbols) {
  // 오류 복구 중에는 모든 기호가 유효하다고 온다
  if (valid_symbols[ERROR_SENTINEL] || !valid_symbols[LINE_START]) return false;
  while (lexer->lookahead == ' ' || lexer->lookahead == '\t' || lexer->lookahead == '\r' ||
         lexer->lookahead == '\n' || lexer->lookahead == ',') {
    lexer->advance(lexer, true);
  }
  if (lexer->eof(lexer) || lexer->get_column(lexer) != 0 || !starts_entry(lexer->lookahead)) return false;
  lexer->mark_end(lexer);
  lexer->result_symbol = LINE_START;
  return true;
}
