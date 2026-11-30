# ironteams-whisper: the speech-to-text helper program (docs/designs/speech-to-text.md, section 1).
# Built in CI only (.github/workflows/whisper-helper.yml), one build per target and GPU kind:
#
#   cmake -B build -DCMAKE_BUILD_TYPE=Release -DIRONTEAMS_GPU=none|vulkan|metal
#   cmake --build build --config Release
#
# The program lands in build/bin/ironteams-whisper[.exe].
cmake_minimum_required(VERSION 3.21)

# Before project(): the deployment target of the app's macOS build (release-add.yml).
set(CMAKE_OSX_DEPLOYMENT_TARGET "11.0" CACHE STRING "Minimum macOS version")
# Static MSVC runtime (/MT) in every target, also in whisper.cpp's, whose cmake_minimum_required
# (3.5) would otherwise leave this policy OLD and ignore CMAKE_MSVC_RUNTIME_LIBRARY.
set(CMAKE_POLICY_DEFAULT_CMP0091 NEW)
set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded")

project(ironteams-whisper LANGUAGES C CXX)

# The helper's own version: whisper.cpp's version, then a build number of ours. Must equal
# HELPER_VERSION in crates/stt and HELPER_VERSION in whisper-helper.yml.
set(IRONTEAMS_WHISPER_VERSION "1.9.6-1")

set(IRONTEAMS_GPU "none" CACHE STRING "GPU backend: none, vulkan or metal")
set_property(CACHE IRONTEAMS_GPU PROPERTY STRINGS none vulkan metal)
if (NOT IRONTEAMS_GPU MATCHES "^(none|vulkan|metal)$")
    message(FATAL_ERROR "IRONTEAMS_GPU must be none, vulkan or metal, not '${IRONTEAMS_GPU}'")
endif()

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

# whisper.cpp v1.9.6, pinned by commit and by the archive's SHA-256.
set(BUILD_SHARED_LIBS OFF CACHE BOOL "" FORCE)
set(WHISPER_BUILD_EXAMPLES OFF CACHE BOOL "" FORCE)
set(WHISPER_BUILD_TESTS OFF CACHE BOOL "" FORCE)
set(WHISPER_BUILD_SERVER OFF CACHE BOOL "" FORCE)
set(WHISPER_ALL_WARNINGS OFF CACHE BOOL "" FORCE)
set(WHISPER_SDL2 OFF CACHE BOOL "" FORCE)
set(WHISPER_CURL OFF CACHE BOOL "" FORCE)
set(GGML_NATIVE OFF CACHE BOOL "" FORCE)
set(GGML_OPENMP OFF CACHE BOOL "" FORCE)
set(GGML_CCACHE OFF CACHE BOOL "" FORCE)
if (CMAKE_SYSTEM_PROCESSOR MATCHES "^(x86_64|AMD64|amd64)$")
    # The setup check refuses CPUs without these four (section 3), so the build may use them.
    foreach (flag GGML_AVX GGML_AVX2 GGML_FMA GGML_F16C GGML_BMI2)
        set(${flag} ON CACHE BOOL "" FORCE)
    endforeach()
    foreach (flag GGML_AVX512 GGML_AVX512_VBMI GGML_AVX512_VNNI GGML_AVX512_BF16 GGML_AVX_VNNI GGML_AMX_TILE GGML_AMX_INT8 GGML_AMX_BF16)
        set(${flag} OFF CACHE BOOL "" FORCE)
    endforeach()
endif()
# No BLAS: on macOS, ggml's BLAS backend uses Accelerate's new LAPACK interface
# (cblas_sgemm$NEWLAPACK, macOS 13.3+), which would stop the program from starting on macOS 11.
set(GGML_BLAS OFF CACHE BOOL "" FORCE)
set(GGML_VULKAN OFF CACHE BOOL "" FORCE)
set(GGML_METAL OFF CACHE BOOL "" FORCE)
if (IRONTEAMS_GPU STREQUAL "vulkan")
    set(GGML_VULKAN ON CACHE BOOL "" FORCE)
elseif (IRONTEAMS_GPU STREQUAL "metal")
    set(GGML_METAL ON CACHE BOOL "" FORCE)
    set(GGML_METAL_EMBED_LIBRARY ON CACHE BOOL "" FORCE)
endif()

include(FetchContent)
FetchContent_Declare(whisper
    URL https://github.com/ggml-org/whisper.cpp/archive/96ec4d9823e9d0211944172da35f9f29134af990.tar.gz
    URL_HASH SHA256=4d46e659151f31535b3947e322a58b0c604d3cbe93dfb284294e989a19d25ad7
    DOWNLOAD_EXTRACT_TIMESTAMP TRUE)
FetchContent_MakeAvailable(whisper)

add_executable(ironteams-whisper main.cpp)
target_link_libraries(ironteams-whisper PRIVATE whisper ggml)
target_compile_definitions(ironteams-whisper PRIVATE
    IRONTEAMS_WHISPER_VERSION="${IRONTEAMS_WHISPER_VERSION}")
set_target_properties(ironteams-whisper PROPERTIES
    RUNTIME_OUTPUT_DIRECTORY ${CMAKE_BINARY_DIR}/bin
    RUNTIME_OUTPUT_DIRECTORY_RELEASE ${CMAKE_BINARY_DIR}/bin)

if (CMAKE_SYSTEM_NAME STREQUAL "Linux")
    target_link_options(ironteams-whisper PRIVATE -static-libstdc++ -static-libgcc)
    # No RUNPATH into the build machine's Vulkan SDK: the system's libvulkan.so.1 is used.
    set_target_properties(ironteams-whisper PROPERTIES SKIP_BUILD_RPATH ON)
endif()

if (WIN32 AND IRONTEAMS_GPU STREQUAL "vulkan")
    # vulkan-1.dll loads on first use, after main() checked that it exists (exit code 4 if not),
    # so a PC without a Vulkan driver gets no "System Error" box.
    target_link_libraries(ironteams-whisper PRIVATE delayimp)
    target_link_options(ironteams-whisper PRIVATE "/DELAYLOAD:vulkan-1.dll")
    target_compile_definitions(ironteams-whisper PRIVATE IRONTEAMS_DELAYLOAD_VULKAN)
endif()
