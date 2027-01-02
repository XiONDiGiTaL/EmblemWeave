// SPDX-License-Identifier: GPL-3.0-or-later
// A shared library without the nxmod_init entry point: the loader must reject it and keep loading
// the other mods in the folder.
#if defined(_WIN32)
#define TEST_MOD_EXPORT extern "C" __declspec(dllexport)
#else
#define TEST_MOD_EXPORT extern "C" __attribute__((visibility("default")))
#endif

TEST_MOD_EXPORT int unrelated_symbol() { return 7; }
