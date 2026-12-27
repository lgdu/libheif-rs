# SPDX-License-Identifier: LGPL-3.0-or-later
# In 1.23.7 heif-enc uses one guard for two unrelated sets of calls.
# Enable only metadata code that uses the stable ABI. Leave the source
# checkout and the experimental tili and pyramid branches untouched.
set(examples "${libheif_SOURCE_DIR}/examples")
file(READ "${examples}/heif_enc.cc" source)
foreach(anchor IN ITEMS
    "#include \"vmt.h\"" "std::string option_turtle_file" "const int OPTION_TURTLE"
    "struct TurtleContentIDs" "    {(char* const) \"component-content-ids\""
    "    {(char* const) \"vmt-metadata\"" "            << \"      --add-mime-item"
    "            << \"      --component-content-ids" "            << \"      --vmt-metadata"
    "      if (tile_content_ids)" "      case OPTION_TURTLE:"
    "  // --- attach Turtle" "    TurtleContentIDs turtle_ids"
    "      handle = encode_tiled" "    if (!option_turtle_file.empty()"
    "  if (!vmt_metadata_file.empty()")
  set(guard "#if HEIF_ENABLE_EXPERIMENTAL_FEATURES\n${anchor}")
  string(FIND "${source}" "${guard}" position)
  if(position EQUAL -1)
    message(FATAL_ERROR "Review the upstream metadata guard before enabling ${anchor}")
  endif()
  string(REPLACE "${guard}" "#if 1 // metadata via public C ABI\n${anchor}" source "${source}")
endforeach()
set(encoder "${CMAKE_CURRENT_BINARY_DIR}/examples/heif_enc_metadata.cc")
file(GENERATE OUTPUT "${encoder}" CONTENT "${source}")
unset(source)
get_target_property(files heif-enc SOURCES)
list(REMOVE_ITEM files heif_enc.cc)
set_property(TARGET heif-enc PROPERTY SOURCES "${files}")
target_sources(heif-enc PRIVATE "${encoder}")
target_include_directories(heif-enc PRIVATE "${examples}")
