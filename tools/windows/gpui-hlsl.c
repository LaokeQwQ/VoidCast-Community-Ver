// Small Windows build utility for GPUI 0.2.2's shader header invocations.
// Uses the OS shader compiler when the full Windows SDK tools are unavailable.
// This utility is never loaded into Studio and is not part of the distribution.
#define COBJMACROS
#include <windows.h>
#include <d3dcompiler.h>
#include <stdio.h>
#include <wchar.h>

typedef HRESULT (WINAPI *compile_file_fn)(LPCWSTR, const D3D_SHADER_MACRO *,
    ID3DInclude *, LPCSTR, LPCSTR, UINT, UINT, ID3DBlob **, ID3DBlob **);

int wmain(int argc, wchar_t **argv) {
    if (argc != 11 || wcscmp(argv[1], L"/T") || wcscmp(argv[3], L"/E") ||
        wcscmp(argv[5], L"/Fh") || wcscmp(argv[7], L"/Vn") || wcscmp(argv[9], L"/O3")) {
        fputs("Expected GPUI's /T /E /Fh /Vn /O3 shader invocation\n", stderr);
        return 2;
    }
    char target[64], entry[256], name[256];
    if (!WideCharToMultiByte(CP_UTF8, 0, argv[2], -1, target, sizeof target, NULL, NULL) ||
        !WideCharToMultiByte(CP_UTF8, 0, argv[4], -1, entry, sizeof entry, NULL, NULL) ||
        !WideCharToMultiByte(CP_UTF8, 0, argv[8], -1, name, sizeof name, NULL, NULL)) return 2;

    HMODULE module = LoadLibraryExW(L"d3dcompiler_47.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!module) return 3;
    compile_file_fn compile = (compile_file_fn)GetProcAddress(module, "D3DCompileFromFile");
    if (!compile) return 3;
    ID3DBlob *blob = NULL, *error = NULL;
    HRESULT hr = compile(argv[10], NULL, D3D_COMPILE_STANDARD_FILE_INCLUDE, entry, target,
                         D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &blob, &error);
    if (error) {
        fwrite(ID3D10Blob_GetBufferPointer(error), 1, ID3D10Blob_GetBufferSize(error), stderr);
        ID3D10Blob_Release(error);
    }
    if (FAILED(hr) || !blob) return 4;
    FILE *out = _wfopen(argv[6], L"wb");
    if (!out) return 5;
    fprintf(out, "const BYTE %s[] = {\n", name);
    unsigned char *bytes = ID3D10Blob_GetBufferPointer(blob);
    for (size_t i=0; i<ID3D10Blob_GetBufferSize(blob); i++) {
        fprintf(out, "%u,%s", bytes[i], ((i+1)%24==0) ? "\n" : "");
    }
    fputs("\n};\n", out);
    ID3D10Blob_Release(blob);
    FreeLibrary(module);
    return fclose(out) != 0;
}
