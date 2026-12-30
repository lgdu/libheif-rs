cmake_minimum_required(VERSION 3.22)
project(heif_example LANGUAGES C CXX)
find_package(libheif REQUIRED CONFIG)
add_library(heif_example SHARED client.cpp)
target_compile_features(heif_example PRIVATE cxx_std_17)
target_link_libraries(heif_example PRIVATE libheif::heif jnigraphics)

# The archive can be used independently of the shared library.
add_library(heif_static_example SHARED client.c)
target_compile_definitions(heif_static_example PRIVATE LIBHEIF_STATIC_BUILD)
target_link_libraries(heif_static_example PRIVATE libheif::heif_static)
