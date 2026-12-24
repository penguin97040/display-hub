# Writes a C file holding a font file's bytes, between the _start and _end names that ESP-IDF's
# EMBED_FILES gives them and ui_font.c uses. Run by the build:
#   cmake -DIN=<font file> -DNAME=<symbol name> -DOUT=<C file> -P embed_font.cmake
#
# ui_font.c takes the size as _end minus _start, so the two must be neighbours in memory. MSVC's
# linker puts the parts of a section in the order of what follows the "$" in their names.
file(READ "${IN}" hex HEX)
string(REGEX REPLACE "(..)" "0x\\1," bytes "${hex}")
file(WRITE "${OUT}" "// Made by embed_font.cmake. Don't edit.
#include <stdint.h>
#pragma section(\".rdata$${NAME}_1\", read)
#pragma section(\".rdata$${NAME}_2\", read)
__declspec(allocate(\".rdata$${NAME}_1\")) extern const uint8_t _binary_${NAME}_start[] = {${bytes}};
__declspec(allocate(\".rdata$${NAME}_2\")) extern const uint8_t _binary_${NAME}_end[] = {0};
")
