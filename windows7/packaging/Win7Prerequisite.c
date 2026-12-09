#define UNICODE
#define _UNICODE
#define _WIN32_WINNT 0x0601
#include <windows.h>
#include <msi.h>
#include <msiquery.h>
#include <wintrust.h>
#include <softpub.h>
#include <wincrypt.h>
#include <shlobj.h>

/* No C runtime startup: the action must also load on a clean Win7 without UCRT. */
BOOL WINAPI Win7PrerequisiteEntry(HINSTANCE instance, DWORD reason, LPVOID reserved) {
    (void)instance; (void)reason; (void)reserved;
    return TRUE;
}

static UINT failure(MSIHANDLE install, const wchar_t *message) {
    MSIHANDLE record = MsiCreateRecord(1);
    if (record) {
        MsiRecordSetStringW(record, 0, L"Feiling Win7 prerequisite: [1]");
        MsiRecordSetStringW(record, 1, message);
        MsiProcessMessage(install, INSTALLMESSAGE_ERROR, record);
        MsiCloseHandle(record);
    }
    return ERROR_INSTALL_FAILURE;
}

static BOOL registry_version(void) {
    HKEY key = NULL;
    wchar_t version[64] = {0}; DWORD size = sizeof(version), type = 0;
    LONG result = RegOpenKeyExW(HKEY_LOCAL_MACHINE,
        L"SOFTWARE\\Microsoft\\EdgeUpdate\\Clients\\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}",
        0, KEY_QUERY_VALUE | KEY_WOW64_32KEY, &key);
    if (result != ERROR_SUCCESS) return FALSE;
    result = RegQueryValueExW(key, L"pv", NULL, &type, (BYTE *)version, &size);
    RegCloseKey(key);
    return result == ERROR_SUCCESS && type == REG_SZ && size >= sizeof(wchar_t)
        && size <= sizeof(version) && version[size / sizeof(wchar_t) - 1] == 0
        && lstrcmpW(version, L"109.0.1518.140") == 0;
}

static BOOL file_version(const wchar_t *path) {
    DWORD ignored = 0, size = GetFileVersionInfoSizeW(path, &ignored);
    if (!size || size > 4 * 1024 * 1024) return FALSE;
    void *buffer = HeapAlloc(GetProcessHeap(), 0, size);
    if (!buffer) return FALSE;
    VS_FIXEDFILEINFO *info = NULL; UINT length = 0;
    BOOL valid = GetFileVersionInfoW(path, 0, size, buffer)
        && VerQueryValueW(buffer, L"\\", (void **)&info, &length)
        && length >= sizeof(*info) && info->dwSignature == 0xfeef04bd
        && info->dwFileVersionMS == ((109UL << 16) | 0)
        && info->dwFileVersionLS == ((1518UL << 16) | 140);
    HeapFree(GetProcessHeap(), 0, buffer);
    return valid;
}

static BOOL read_exact(HANDLE file, void *buffer, DWORD count) {
    DWORD read = 0;
    return ReadFile(file, buffer, count, &read, NULL) && read == count;
}

static BOOL amd64(HANDLE file) {
    IMAGE_DOS_HEADER dos; DWORD signature; IMAGE_FILE_HEADER header;
    LARGE_INTEGER length, offset;
    if (!GetFileSizeEx(file, &length) || !read_exact(file, &dos, sizeof(dos))
        || dos.e_magic != IMAGE_DOS_SIGNATURE || dos.e_lfanew < (LONG)sizeof(dos)
        || (LONGLONG)dos.e_lfanew + (LONGLONG)(sizeof(signature) + sizeof(header)) > length.QuadPart) return FALSE;
    offset.QuadPart = dos.e_lfanew;
    return SetFilePointerEx(file, offset, NULL, FILE_BEGIN)
        && read_exact(file, &signature, sizeof(signature)) && signature == IMAGE_NT_SIGNATURE
        && read_exact(file, &header, sizeof(header)) && header.Machine == IMAGE_FILE_MACHINE_AMD64;
}

static BOOL microsoft_trust(const wchar_t *path, HANDLE file) {
    GUID action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    WINTRUST_FILE_INFO info = {0}; WINTRUST_DATA data = {0};
    info.cbStruct = sizeof(info); info.pcwszFilePath = path; info.hFile = file;
    data.cbStruct = sizeof(data); data.dwUIChoice = WTD_UI_NONE;
    data.dwUnionChoice = WTD_CHOICE_FILE; data.pFile = &info;
    data.dwStateAction = WTD_STATEACTION_VERIFY;
    /* Validate Authenticode and the local trust chain without installing roots.
       This is not a promise of online certificate-revocation availability. */
    data.fdwRevocationChecks = WTD_REVOKE_NONE;
    data.dwProvFlags = WTD_CACHE_ONLY_URL_RETRIEVAL;
    LONG result = WinVerifyTrust(NULL, &action, &data);
    BOOL valid = FALSE;
    if (result == ERROR_SUCCESS) {
        CRYPT_PROVIDER_DATA *provider = WTHelperProvDataFromStateData(data.hWVTStateData);
        CRYPT_PROVIDER_SGNR *signer = provider ? WTHelperGetProvSignerFromChain(provider, 0, FALSE, 0) : NULL;
        if (signer && signer->csCertChain && signer->pasCertChain[0].pCert) {
            wchar_t organization[128] = {0};
            CertGetNameStringW(signer->pasCertChain[0].pCert, CERT_NAME_ATTR_TYPE, 0,
                (void *)szOID_ORGANIZATION_NAME, organization, 128);
            valid = lstrcmpW(organization, L"Microsoft Corporation") == 0;
        }
    }
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    WinVerifyTrust(NULL, &action, &data);
    return valid;
}

__declspec(dllexport) UINT __stdcall CheckWin7Prerequisites(MSIHANDLE install) {
    wchar_t path[MAX_PATH];
    if (!registry_version()) return failure(install, L"Engineer must first install WebView2 109.0.1518.140 x64 per-machine.");
    if (FAILED(SHGetFolderPathW(NULL, CSIDL_PROGRAM_FILESX86, NULL, SHGFP_TYPE_CURRENT, path)))
        return failure(install, L"Cannot locate Program Files (x86).");
    const wchar_t *suffix = L"\\Microsoft\\EdgeWebView\\Application\\109.0.1518.140\\msedgewebview2.exe";
    if (lstrlenW(path) + lstrlenW(suffix) >= MAX_PATH) return failure(install, L"Runtime path is too long.");
    lstrcatW(path, suffix);
    /* Deny write/delete sharing while inspecting the exact Runtime file. */
    HANDLE file = CreateFileW(path, GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, NULL);
    if (file == INVALID_HANDLE_VALUE) return failure(install, L"Runtime executable is missing or unavailable.");
    BOOL valid = amd64(file) && file_version(path) && microsoft_trust(path, file);
    CloseHandle(file);
    if (!valid) return failure(install, L"Runtime version, x64 architecture or Microsoft signature/trust validation failed. Client was not changed.");
    return ERROR_SUCCESS;
}

/* Deferred, in the system context, after the program files have been written.
   A ZIP update leaves a journal next to the program folder that records the files it installed. Once this
   MSI has replaced those files the journal no longer describes them, and the updater then refuses every
   later update ("Completed installation changed") after the Client has already closed. A finished journal
   is moved to the history folder, where the updater itself puts it before the next update. An unfinished
   one (an update still being recovered) is left alone. Never fails the installation. */
static void note(MSIHANDLE install, const wchar_t *message) {
    MSIHANDLE record = MsiCreateRecord(1);
    if (record) {
        MsiRecordSetStringW(record, 0, L"Feiling Win7 update journal: [1]");
        MsiRecordSetStringW(record, 1, message);
        MsiProcessMessage(install, INSTALLMESSAGE_INFO, record);
        MsiCloseHandle(record);
    }
}

static BOOL present(const wchar_t *path) { return GetFileAttributesW(path) != INVALID_FILE_ATTRIBUTES; }

static BOOL plain_folder(const wchar_t *path) {
    DWORD attributes = GetFileAttributesW(path);
    return attributes != INVALID_FILE_ATTRIBUTES && (attributes & FILE_ATTRIBUTE_DIRECTORY)
        && !(attributes & FILE_ATTRIBUTE_REPARSE_POINT);
}

static BOOL join(wchar_t *out, const wchar_t *left, const wchar_t *right) {
    if (lstrlenW(left) + lstrlenW(right) >= MAX_PATH) return FALSE;
    lstrcpyW(out, left); lstrcatW(out, right);
    return TRUE;
}

__declspec(dllexport) UINT __stdcall ArchiveCompletedUpdate(MSIHANDLE install) {
    /* Static: without the C runtime there is no stack probe for more than a page of locals. */
    static wchar_t base[MAX_PATH], root[MAX_PATH], committed[MAX_PATH], recovered[MAX_PATH], lock[MAX_PATH];
    static wchar_t history[MAX_PATH], destination[MAX_PATH], name[40], command[MAX_PATH + 80];
    if (FAILED(SHGetFolderPathW(NULL, CSIDL_PROGRAM_FILES, NULL, SHGFP_TYPE_CURRENT, base))) return ERROR_SUCCESS;
    if (!join(root, base, L"\\FeilingClient.legacy-recovery") || !plain_folder(root)) return ERROR_SUCCESS;
    if (!join(committed, root, L"\\committed") || !join(recovered, root, L"\\recovered")
        || !join(lock, base, L"\\FeilingClient.legacy-update.lock")
        || !join(history, base, L"\\FeilingClient.legacy-history")) return ERROR_SUCCESS;
    if (present(committed) == present(recovered)) { note(install, L"unfinished journal left in place"); return ERROR_SUCCESS; }

    /* The lock the updater and its recovery task hold while they work on the journal. */
    HANDLE held = CreateFileW(lock, GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        NULL, OPEN_ALWAYS, FILE_ATTRIBUTE_NORMAL, NULL);
    if (held == INVALID_HANDLE_VALUE) { note(install, L"lock unavailable; journal left in place"); return ERROR_SUCCESS; }
    OVERLAPPED range; SecureZeroMemory(&range, sizeof(range));
    BOOL locked = FALSE;
    for (int attempt = 0; attempt < 40 && !locked; attempt++) {
        locked = LockFileEx(held, LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY, 0, MAXDWORD, MAXDWORD, &range);
        if (!locked) Sleep(500);
    }
    BOOL moved = FALSE;
    if (!locked) note(install, L"updater busy; journal left in place");
    else {
        /* History entries are named by nanoseconds since 1970, as the updater names them. */
        FILETIME now; GetSystemTimeAsFileTime(&now);
        unsigned long long ticks = (((unsigned long long)now.dwHighDateTime << 32) | now.dwLowDateTime) - 116444736000000000ULL;
        int length = 0; wchar_t digits[24];
        do { digits[length++] = (wchar_t)(L'0' + ticks % 10); ticks /= 10; } while (ticks && length < 22);
        int at = 0; name[at++] = L'\\';
        while (length) name[at++] = digits[--length];
        name[at++] = L'0'; name[at++] = L'0'; name[at] = 0;
        if (!present(history)) CreateDirectoryW(history, NULL);
        if (plain_folder(history) && join(destination, history, name) && !present(destination)
            && present(committed) != present(recovered))
            moved = MoveFileExW(root, destination, MOVEFILE_WRITE_THROUGH);
        note(install, moved ? L"finished journal moved to history" : L"journal could not be moved; left in place");
        UnlockFileEx(held, 0, MAXDWORD, MAXDWORD, &range);
    }
    CloseHandle(held);
    if (!moved) return ERROR_SUCCESS;

    /* Its recovery task ran a helper inside the journal; the updater registers it again at the next update. */
    UINT system = GetSystemDirectoryW(command + 1, MAX_PATH);
    if (system && system < MAX_PATH) {
        command[0] = L'"';
        lstrcatW(command, L"\\schtasks.exe\" /Delete /TN FeilingClientWin7LegacyRecovery /F");
        STARTUPINFOW startup; PROCESS_INFORMATION process;
        SecureZeroMemory(&startup, sizeof(startup)); startup.cb = sizeof(startup);
        if (CreateProcessW(NULL, command, NULL, NULL, FALSE, CREATE_NO_WINDOW, NULL, NULL, &startup, &process)) {
            WaitForSingleObject(process.hProcess, 20000);
            CloseHandle(process.hThread); CloseHandle(process.hProcess);
        }
    }
    return ERROR_SUCCESS;
}

