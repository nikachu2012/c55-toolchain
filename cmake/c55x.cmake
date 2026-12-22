# CMake toolchain file:
#   cmake -B build -G Ninja -DCMAKE_TOOLCHAIN_FILE=/path/to/cmake/c55x.cmake -DC55_CPU=c5515
# The tools are looked up in C55_ROOT (or C55_ROOT/bin), then in PATH.
set(CMAKE_SYSTEM_NAME Generic)
set(CMAKE_SYSTEM_PROCESSOR c55x)
set(C55_ROOT "$ENV{C55_ROOT}" CACHE PATH "Directory of the C55x tools")
set(C55_CPU sim CACHE STRING "Built-in memory map: sim, c5509a, c5510 or c5515")
list(APPEND CMAKE_TRY_COMPILE_PLATFORM_VARIABLES C55_ROOT C55_CPU)

foreach(t cc ar sim objcopy)
    string(TOUPPER ${t} T)
    find_program(C55_${T} c55-${t} HINTS ${C55_ROOT} ${C55_ROOT}/bin NO_CMAKE_FIND_ROOT_PATH)
    if(NOT C55_${T})
        message(FATAL_ERROR "c55-${t} not found; set C55_ROOT or PATH")
    endif()
endforeach()

set(CMAKE_C_COMPILER ${C55_CC})
set(CMAKE_ASM_COMPILER ${C55_CC})
set(CMAKE_AR ${C55_AR} CACHE FILEPATH "" FORCE)
set(CMAKE_RANLIB "" CACHE FILEPATH "" FORCE)
# the compiler is not one that CMake knows
set(CMAKE_C_COMPILER_FORCED TRUE)
set(CMAKE_ASM_COMPILER_FORCED TRUE)
set(CMAKE_C_OUTPUT_EXTENSION .obj)
set(CMAKE_ASM_OUTPUT_EXTENSION .obj)
set(CMAKE_ASM_SOURCE_FILE_EXTENSIONS asm;s)

set(CMAKE_DEPFILE_FLAGS_C "-MD -MT <DEP_TARGET> -MF <DEP_FILE>")
set(CMAKE_C_DEPFILE_FORMAT gcc)
set(CMAKE_C_DEPENDS_USE_COMPILER TRUE)

set(CMAKE_C_FLAGS_RELEASE_INIT "-O2 -DNDEBUG")
set(CMAKE_C_FLAGS_DEBUG_INIT "-O0")
set(CMAKE_C_COMPILE_OBJECT "<CMAKE_C_COMPILER> <DEFINES> <INCLUDES> <FLAGS> -c <SOURCE> -o <OBJECT>")
set(CMAKE_ASM_COMPILE_OBJECT "<CMAKE_ASM_COMPILER> <DEFINES> <INCLUDES> <FLAGS> -c <SOURCE> -o <OBJECT>")
foreach(l C ASM)
    set(CMAKE_${l}_LINK_EXECUTABLE "<CMAKE_C_COMPILER> -mcpu=${C55_CPU} <LINK_FLAGS> <OBJECTS> <LINK_LIBRARIES> -o <TARGET>")
    set(CMAKE_${l}_CREATE_STATIC_LIBRARY "<CMAKE_AR> r <TARGET> <OBJECTS>")
endforeach()
# add_custom_command/add_test run programs on the simulator
set(CMAKE_CROSSCOMPILING_EMULATOR ${C55_SIM})
