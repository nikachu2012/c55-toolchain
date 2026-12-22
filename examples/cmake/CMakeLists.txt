# cmake -B build -G Ninja -DCMAKE_TOOLCHAIN_FILE=../../cmake/c55x.cmake && cmake --build build && ctest --test-dir build
cmake_minimum_required(VERSION 3.16)
project(c55x_demo C ASM)
enable_testing()

add_library(squares STATIC ../asm/squares.asm)
add_executable(demo ../asm/main.c)
target_link_libraries(demo squares)
target_link_options(demo PRIVATE -m demo.map -stack 2048)
add_test(NAME demo COMMAND demo)
set_tests_properties(demo PROPERTIES PASS_REGULAR_EXPRESSION "160014")
