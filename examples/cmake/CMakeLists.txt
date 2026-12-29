# SPDX-License-Identifier: LGPL-3.0-or-later
cmake_minimum_required(VERSION 3.21)
project(heif_clients LANGUAGES C)
set(HEIF_SDK "" CACHE PATH "Extracted Ubuntu SDK directory")
set(HEIC_SAMPLE "${CMAKE_CURRENT_SOURCE_DIR}/card-active.heic" CACHE FILEPATH "HEIC input")
set(AVIF_SAMPLE "${CMAKE_CURRENT_SOURCE_DIR}/card-active.avif" CACHE FILEPATH "AVIF input")

if(NOT EXISTS "${HEIF_SDK}/select-decoder.c" OR NOT EXISTS "${HEIF_SDK}/lib/libheif.a")
  message(FATAL_ERROR "Set HEIF_SDK to an extracted Linux SDK containing both library forms")
endif()
set(libheif_DIR "${HEIF_SDK}/lib/cmake/libheif")
find_package(libheif 1.23.7 EXACT CONFIG REQUIRED NO_DEFAULT_PATH)
add_executable(read-shared "${HEIF_SDK}/select-decoder.c")
target_link_libraries(read-shared PRIVATE libheif::heif)
add_executable(read-static "${HEIF_SDK}/select-decoder.c")
target_link_libraries(read-static PRIVATE libheif::heif_static)

# A library directory also found in LIBRARY_PATH can be classified as
# implicit. Preserve the build-tree runtime paths in that case too.
set_property(TARGET read-shared PROPERTY BUILD_RPATH "$<TARGET_FILE_DIR:libheif::heif>")
set_property(TARGET read-static PROPERTY BUILD_RPATH "${HEIF_SDK}/libde265-rs/lib")

enable_testing()
foreach(format IN ITEMS HEIC AVIF)
  add_test(NAME "compare-${format}" COMMAND "${CMAKE_COMMAND}"
    "-DSDK=${HEIF_SDK}"
    "-DSHARED=$<TARGET_FILE:read-shared>"
    "-DSTATIC=$<TARGET_FILE:read-static>"
    "-DFORMAT=${format}"
    "-DIMAGE=${${format}_SAMPLE}"
    -P "${CMAKE_CURRENT_SOURCE_DIR}/compare.cmake")
endforeach()
