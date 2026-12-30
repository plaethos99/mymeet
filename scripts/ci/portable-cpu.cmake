# Loaded through CMAKE_PROJECT_INCLUDE by the release workflow. whisper.cpp
# otherwise tunes itself to the build machine's CPU, and GitHub's servers have
# AVX-512, which would crash the app on most PCs. OFF gives an AVX2 build.
set(GGML_NATIVE OFF CACHE BOOL "Build for any AVX2 CPU" FORCE)
