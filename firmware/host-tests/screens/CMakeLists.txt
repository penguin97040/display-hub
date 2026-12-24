# Pictures of the display's own screens, made on a Windows computer from the firmware's real
# screen code (README.md). Not part of CI, and not part of ../CMakeLists.txt.
cmake_minimum_required(VERSION 3.20)
project(dh_screens C)

if(NOT MSVC)
    # embed_font.cmake puts the fonts in with MSVC's own words.
    message(FATAL_ERROR "This builds with MSVC only: see README.md.")
endif()

get_filename_component(DH_OWN_FIRMWARE "${CMAKE_CURRENT_LIST_DIR}/../.." ABSOLUTE)
set(DH_FIRMWARE_DIR "${DH_OWN_FIRMWARE}" CACHE PATH "The firmware/ folder to picture")
set(DH_LVGL_DIR "${DH_FIRMWARE_DIR}/managed_components/lvgl__lvgl" CACHE PATH
    "LVGL's folder, as ESP-IDF's component manager fetched it")

if(NOT EXISTS "${DH_LVGL_DIR}/lvgl.h")
    message(FATAL_ERROR "No LVGL in ${DH_LVGL_DIR}. Set -DDH_LVGL_DIR=<its folder>.")
endif()
get_filename_component(DH_FONT_DIR "${DH_FIRMWARE_DIR}/../assets/fonts" ABSOLUTE)
get_filename_component(DH_PROTOCOL_DIR "${DH_FIRMWARE_DIR}/../protocol/v1" ABSOLUTE)

set(CMAKE_C_STANDARD 11)
set(CMAKE_C_STANDARD_REQUIRED ON)
add_compile_options(/utf-8 /MP /wd5105)
add_compile_definitions(_CRT_SECURE_NO_WARNINGS LV_CONF_INCLUDE_SIMPLE)

# The version the footer shows: the firmware's own.
file(STRINGS "${DH_FIRMWARE_DIR}/CMakeLists.txt" version_line REGEX "^set\\(PROJECT_VER \"[0-9]")
string(REGEX MATCH "[0-9]+\\.[0-9]+\\.[0-9]+" DH_VERSION "${version_line}")
if(DH_VERSION STREQUAL "")
    message(FATAL_ERROR "No PROJECT_VER in ${DH_FIRMWARE_DIR}/CMakeLists.txt")
endif()

file(GLOB_RECURSE lvgl_sources CONFIGURE_DEPENDS "${DH_LVGL_DIR}/src/*.c")
add_library(lvgl STATIC ${lvgl_sources})
target_include_directories(lvgl PUBLIC
    "${CMAKE_CURRENT_LIST_DIR}/include" "${DH_LVGL_DIR}" "${DH_LVGL_DIR}/include")
target_compile_options(lvgl PRIVATE /w)

# dh_core without its cryptography, which needs Mbed TLS and which no screen uses.
file(GLOB core_sources CONFIGURE_DEPENDS "${DH_FIRMWARE_DIR}/components/dh_core/src/*.c")
list(FILTER core_sources EXCLUDE REGEX "/dh_crypto\\.c$")
add_library(dh_core STATIC ${core_sources})
target_include_directories(dh_core PUBLIC
    "${CMAKE_CURRENT_LIST_DIR}/include" "${DH_FIRMWARE_DIR}/components/dh_core/include")

foreach(weight Regular SemiBold)
    set(font "${DH_FONT_DIR}/Geist-${weight}.ttf")
    set(made "${CMAKE_CURRENT_BINARY_DIR}/Geist-${weight}.c")
    add_custom_command(OUTPUT "${made}"
        COMMAND "${CMAKE_COMMAND}" "-DIN=${font}" "-DNAME=Geist_${weight}_ttf" "-DOUT=${made}"
                -P "${CMAKE_CURRENT_LIST_DIR}/embed_font.cmake"
        DEPENDS "${font}" "${CMAKE_CURRENT_LIST_DIR}/embed_font.cmake"
        VERBATIM)
    list(APPEND font_sources "${made}")
endforeach()

# The real screen code: every ui*.c there is, so a new one needs no change here. storage_key.c
# gives the storage screens their real reasons.
file(GLOB ui_sources CONFIGURE_DEPENDS "${DH_FIRMWARE_DIR}/main/ui*.c")
add_library(dh_ui STATIC ${ui_sources} "${DH_FIRMWARE_DIR}/main/storage_key.c" host.c
    ${font_sources})
target_include_directories(dh_ui PUBLIC
    "${CMAKE_CURRENT_LIST_DIR}/include" # ahead of the stand-ins the update tests use
    "${CMAKE_CURRENT_LIST_DIR}"
    "${DH_OWN_FIRMWARE}/host-tests/glue/include"
    "${DH_FIRMWARE_DIR}/main")
target_link_libraries(dh_ui PUBLIC lvgl dh_core)

add_executable(dh_screens screens.c scenes.c)
target_compile_definitions(dh_screens PRIVATE
    DH_VERSION="${DH_VERSION}"
    DH_SNAPSHOT_DIR="${CMAKE_CURRENT_LIST_DIR}/snapshots"
    DH_PROTOCOL_DIR="${DH_PROTOCOL_DIR}")
target_link_libraries(dh_screens PRIVATE dh_ui)

add_executable(dh_widths widths.c)
target_link_libraries(dh_widths PRIVATE dh_ui)
