cmake_minimum_required(VERSION 3.24)
project(VoidCastSpout LANGUAGES CXX)
if(NOT WIN32)
    message(FATAL_ERROR "VoidCast Spout requires Windows with Direct3D 11")
endif()

# Build only when requested. SDK sources and build products stay out of Git.
# For offline builds use -DFETCHCONTENT_SOURCE_DIR_SPOUT2=/path/to/Spout2
include(FetchContent)
set(SPOUT_ARCHIVE "https://codeload.github.com/leadedge/Spout2/zip/6b68a5b4fdeca6130b851e5f9366467a844860e5"
    CACHE STRING "Spout 2.007.018 archive URL or absolute local path")
if(IS_ABSOLUTE "${SPOUT_ARCHIVE}")
    file(TO_CMAKE_PATH "${SPOUT_ARCHIVE}" SPOUT_ARCHIVE)
endif()
FetchContent_Declare(spout2
    # Official 2.007.018 source snapshot. No prebuilt SDK or runtime DLL required.
    URL "${SPOUT_ARCHIVE}"
    URL_HASH SHA256=933ae8753f3fdaae5e8cf2cad20783289c0e0bf64d9fc4e1ed01ad91e6fb235d
    DOWNLOAD_EXTRACT_TIMESTAMP FALSE
)
set(SPOUT_BUILD_LIBRARY OFF CACHE BOOL "" FORCE)
set(SPOUT_BUILD_SPOUTDX ON CACHE BOOL "" FORCE)
set(SKIP_INSTALL_ALL ON CACHE BOOL "" FORCE)
set(SPOUT_BUILD_CMT OFF CACHE BOOL "" FORCE)
set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded$<$<CONFIG:Debug>:Debug>")
FetchContent_MakeAvailable(spout2)

add_executable(voidcast-spout bridge.cpp)
target_compile_features(voidcast-spout PRIVATE cxx_std_17)
target_compile_definitions(voidcast-spout PRIVATE NOMINMAX SPOUT_BUILD_STATIC)
target_link_libraries(voidcast-spout PRIVATE SpoutDX_static)
if(MINGW)
    target_link_options(voidcast-spout PRIVATE -static)
endif()
install(TARGETS voidcast-spout RUNTIME DESTINATION .)
install(FILES "${spout2_SOURCE_DIR}/LICENSE" DESTINATION . RENAME Spout2-LICENSE.txt)
install(FILES "${spout2_SOURCE_DIR}/SPOUTSDK/licence.txt" DESTINATION . RENAME SpoutSDK-LICENSE.txt)
