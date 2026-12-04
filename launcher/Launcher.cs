// The launcher: a small window of three steps, and "All settings" for the rest.
//
//  - 1, the game: asks once for the folder of the player's own copy of the title (a folder is
//    enough: the executable in it is found);
//  - 2, the title profile: says whether victory.exe finds one for that game (its PROFILE line),
//    what is missing, and installs one the player picks or downloaded; choices that need it are
//    greyed or marked with why, and Play asks before it starts without them;
//  - 3, the settings: a preset (Recommended for this PC, or a variation of it) and the display
//    mode; "All settings" has every row in groups, the folders and further switches;
//  - before the title starts, behind a loading screen: the title's shaders are translated (once
//    per build of the layer, title profile and set of switches) and the pipelines earlier runs
//    used are compiled, with the very switches of the run;
//  - starts the title, makes its window what "Display" says, and stays in the background:
//    F1 while playing opens the settings (each marked "at once" or "after restart"), with
//    "Restart the game" and "Quit the game";
//  - makes a desktop shortcut on the first start.
//
// It only starts victory.exe (beside it) with environment switches; nothing of the title is in
// it. Settings: %LOCALAPPDATA%\foxhound-kestrel\launcher.ini. Logs: %LOCALAPPDATA%\foxhound-kestrel\logs.
//
// Built by scripts\build-launcher.ps1 with the C# compiler of the .NET Framework that every
// Windows 10/11 has (C# 5: no newer syntax here).
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.Globalization;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using System.Windows.Forms;
using Microsoft.Win32;

[assembly: AssemblyTitle("foxhound-Kestrel launcher")]
[assembly: AssemblyProduct("foxhound-Kestrel")]
[assembly: AssemblyDescription("Settings and start for the foxhound-Kestrel layer (fork of foxhound)")]
[assembly: AssemblyCompany("readmet3xt-lab")]
[assembly: AssemblyCopyright("GPL-3.0-or-later")]
[assembly: AssemblyVersion("0.8.3.7")]
[assembly: AssemblyFileVersion("0.8.3.7")]

namespace FoxhoundKestrel
{
    // The launcher reads no keys, changes no other program's window and starts no system tools: the
    // game's own window tells it of F1 and F2 (VICTORY_LAUNCHER_KEYS) and takes its display mode itself
    // (VICTORY_DISPLAY). Those things, done from outside the game, made antivirus programs flag it.
    // Authenticode, as the layer checks AMD's and NVIDIA's DLLs before loading them: the file's
    // signature valid (no revocation lookup), and here also its signer named.
    static class Trust
    {
        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        struct FileInfo { public uint Size; public string Path; public IntPtr Handle; public IntPtr Subject; }
        [StructLayout(LayoutKind.Sequential)]
        struct Data
        {
            public uint Size; public IntPtr Policy, Sip; public uint Ui, Revocation, Choice; public IntPtr File;
            public uint StateAction; public IntPtr State, Url; public uint ProvFlags, UiContext; public IntPtr Settings;
        }
        [DllImport("wintrust.dll", CharSet = CharSet.Unicode)]
        static extern int WinVerifyTrust(IntPtr hwnd, [MarshalAs(UnmanagedType.LPStruct)] Guid action, ref Data data);
        static readonly Guid GenericVerifyV2 = new Guid("00AAC56B-CD44-11d0-8CC2-00C04FC295EE");
        static readonly Dictionary<string, bool> seen = new Dictionary<string, bool>(StringComparer.OrdinalIgnoreCase);

        // Whether `path` carries a valid signature whose signer's name holds `signer` (kept per file and time).
        public static bool SignedBy(string path, string signer)
        {
            string key;
            try { key = path + "|" + File.GetLastWriteTimeUtc(path).Ticks; }
            catch (IOException) { return false; }
            catch (UnauthorizedAccessException) { return false; }
            bool ok;
            if (seen.TryGetValue(key, out ok)) return ok;
            FileInfo file = new FileInfo { Size = (uint)Marshal.SizeOf(typeof(FileInfo)), Path = path };
            IntPtr filePtr = Marshal.AllocHGlobal(Marshal.SizeOf(typeof(FileInfo)));
            try
            {
                Marshal.StructureToPtr(file, filePtr, false);
                // WTD_UI_NONE, WTD_REVOKE_NONE, WTD_CHOICE_FILE, WTD_STATEACTION_VERIFY then CLOSE,
                // WTD_REVOCATION_CHECK_NONE | WTD_CACHE_ONLY_URL_RETRIEVAL.
                Data data = new Data { Size = (uint)Marshal.SizeOf(typeof(Data)), Ui = 2, Revocation = 0, Choice = 1, File = filePtr, StateAction = 1, ProvFlags = 0x10 | 0x1000 };
                ok = WinVerifyTrust(IntPtr.Zero, GenericVerifyV2, ref data) == 0;
                data.StateAction = 2;
                WinVerifyTrust(IntPtr.Zero, GenericVerifyV2, ref data);
                Marshal.DestroyStructure(filePtr, typeof(FileInfo));
            }
            finally { Marshal.FreeHGlobal(filePtr); }
            if (ok)
            {
                try { ok = System.Security.Cryptography.X509Certificates.X509Certificate.CreateFromSignedFile(path).Subject.IndexOf(signer, StringComparison.OrdinalIgnoreCase) >= 0; }
                catch (System.Security.Cryptography.CryptographicException) { ok = false; }
            }
            seen[key] = ok;
            return ok;
        }
    }

    // victory.exe is built for processors with AVX2, as the console's are: on one without it, it stops at its first
    // such instruction, before its own check can say why. Asked of Windows (feature 40); a Windows that does not know
    // the feature answers no for every processor, so the player can start all the same, and is not asked again.
    static class CpuCheck
    {
        [DllImport("kernel32.dll")] static extern bool IsProcessorFeaturePresent(int feature);
        const int Avx2 = 40;

        public static string Warning()
        {
            try { if (IsProcessorFeaturePresent(Avx2)) return null; }
            catch (Exception) { return null; }
            return "Windows says this processor lacks AVX2, which the game needs (processors from about 2013 on have it). " +
                "Without it the game stops at once.\n\nStart anyway? (An older Windows may say so of every processor: if the " +
                "game starts, it is not asked again.)";
        }
    }

    static class Native
    {
        [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
        [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
        [DllImport("dxgi.dll")] public static extern int CreateDXGIFactory1([In] ref Guid iid, out IDxgiFactory1 factory);
    }

    // DXGI's list of graphics adapters (only the calls the card choice makes; the others hold their
    // places in the interfaces' tables).
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct DxgiAdapterDesc1
    {
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string Description;
        public uint VendorId, DeviceId, SubSysId, Revision;
        public UIntPtr DedicatedVideoMemory, DedicatedSystemMemory, SharedSystemMemory;
        public uint LuidLow;
        public int LuidHigh;
        public uint Flags;
    }

    [ComImport, InterfaceType(ComInterfaceType.InterfaceIsIUnknown), Guid("29038f61-3839-4626-91fd-086879011a05")]
    interface IDxgiAdapter1
    {
        void SetPrivateData(); void SetPrivateDataInterface(); void GetPrivateData(); void GetParent();
        void EnumOutputs(); void GetDesc(); void CheckInterfaceSupport();
        [PreserveSig] int GetDesc1(out DxgiAdapterDesc1 desc);
    }

    [ComImport, InterfaceType(ComInterfaceType.InterfaceIsIUnknown), Guid("770aae78-f26f-4dba-a829-253c83d1b387")]
    interface IDxgiFactory1
    {
        void SetPrivateData(); void SetPrivateDataInterface(); void GetPrivateData(); void GetParent();
        void EnumAdapters(); void MakeWindowAssociation(); void GetWindowAssociation(); void CreateSwapChain(); void CreateSoftwareAdapter();
        [PreserveSig] int EnumAdapters1(uint index, out IDxgiAdapter1 adapter);
    }

    [ComImport, Guid("00021401-0000-0000-C000-000000000046")] class ShellLinkObject { }

    [ComImport, InterfaceType(ComInterfaceType.InterfaceIsIUnknown), Guid("000214F9-0000-0000-C000-000000000046")]
    interface IShellLinkW
    {
        void GetPath([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder file, int max, IntPtr data, uint flags);
        void GetIDList(out IntPtr list);
        void SetIDList(IntPtr list);
        void GetDescription([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder name, int max);
        void SetDescription([MarshalAs(UnmanagedType.LPWStr)] string name);
        void GetWorkingDirectory([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder dir, int max);
        void SetWorkingDirectory([MarshalAs(UnmanagedType.LPWStr)] string dir);
        void GetArguments([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder args, int max);
        void SetArguments([MarshalAs(UnmanagedType.LPWStr)] string args);
        void GetHotkey(out short key);
        void SetHotkey(short key);
        void GetShowCmd(out int cmd);
        void SetShowCmd(int cmd);
        void GetIconLocation([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder path, int max, out int index);
        void SetIconLocation([MarshalAs(UnmanagedType.LPWStr)] string path, int index);
        void SetRelativePath([MarshalAs(UnmanagedType.LPWStr)] string path, uint reserved);
        void Resolve(IntPtr window, uint flags);
        void SetPath([MarshalAs(UnmanagedType.LPWStr)] string file);
    }

    // launcher.ini: key=value lines; in a value a line break is written as \n, a backslash as two.
    // v0.8.2's launcher reads the same file. A value it does not know is written under "<key>.v2" as
    // "<value>;<what the key itself holds>", and the key itself gets the nearest value v0.8.2 knows (a
    // 3440 output read there as 1440p ran the stock output). If the key changed since (v0.8.2 was used meanwhile), the
    // key wins.
    class Store
    {
        // (KESTREL_TEST_DIR=<folder>: another settings folder, for trying the launcher without touching the player's.)
        public static readonly string Dir = !string.IsNullOrEmpty(Environment.GetEnvironmentVariable("KESTREL_TEST_DIR"))
            ? Environment.GetEnvironmentVariable("KESTREL_TEST_DIR")
            : Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "foxhound-kestrel");
        public static readonly string LogDir = Path.Combine(Dir, "logs");
        readonly Dictionary<string, string> values = new Dictionary<string, string>();
        static string File_ { get { return Path.Combine(Dir, "launcher.ini"); } }

        // Values newer than v0.8.2's launcher, and what it is told instead.
        static readonly Dictionary<string, Dictionary<string, string>> Older = new Dictionary<string, Dictionary<string, string>> {
            { "resolution", new Dictionary<string, string> { { "3440", "1440" } } },
            { "dlss", new Dictionary<string, string> { { "ultraperformance", "performance" } } },
            { "framegen", new Dictionary<string, string> { { "5", "4" }, { "6", "4" } } },
            { "fps", new Dictionary<string, string> { { "none", "60" } } },
        };
        const string Newer = ".v2";

        public static Store Load()
        {
            Store s = new Store();
            try
            {
                foreach (string line in File.ReadAllLines(File_, Encoding.UTF8))
                {
                    int eq = line.IndexOf('=');
                    if (eq > 0) s.values[line.Substring(0, eq)] = Unescape(line.Substring(eq + 1));
                }
            }
            catch (IOException) { }
            catch (UnauthorizedAccessException) { }
            return s;
        }

        // \\ is a backslash, \n a line break (a path may hold "\n" itself).
        static string Unescape(string v)
        {
            StringBuilder b = new StringBuilder(v.Length);
            for (int i = 0; i < v.Length; i++)
            {
                if (v[i] == '\\' && i + 1 < v.Length) { i++; b.Append(v[i] == 'n' ? '\n' : v[i]); }
                else b.Append(v[i]);
            }
            return b.ToString();
        }

        public string Get(string key, string otherwise)
        {
            string v, now;
            if (values.TryGetValue(key + Newer, out v))
            {
                int semi = v.LastIndexOf(';');
                if (semi > 0 && values.TryGetValue(key, out now) && now == v.Substring(semi + 1)) return v.Substring(0, semi);
            }
            return values.TryGetValue(key, out v) ? v : otherwise;
        }

        public bool Has(string key) { return values.ContainsKey(key); }

        public void Set(string key, string value)
        {
            value = value ?? "";
            Dictionary<string, string> map;
            string older;
            if (Older.TryGetValue(key, out map) && map.TryGetValue(value, out older))
            {
                values[key] = older;
                values[key + Newer] = value + ";" + older;
            }
            else
            {
                values[key] = value;
                values.Remove(key + Newer);
            }
        }

        public void Save()
        {
            try
            {
                Directory.CreateDirectory(Dir);
                List<string> lines = new List<string>();
                foreach (KeyValuePair<string, string> p in values) lines.Add(p.Key + "=" + p.Value.Replace("\r", "").Replace("\\", "\\\\").Replace("\n", "\\n"));
                lines.Sort(StringComparer.Ordinal);
                File.WriteAllLines(File_, lines.ToArray(), new UTF8Encoding(false));
            }
            catch (IOException) { }
            catch (UnauthorizedAccessException) { }
        }
    }

    // Whether Windows can give programs the memory the game needs: RAM and page file together (the
    // commit limit). While the game runs the test PC commits about 48 GB in all (31 GB of RAM, the rest
    // in its page file); past the limit allocations fail and the title stops ("Failed to allocate ...").
    // A page file whose size Windows manages grows as needed: no warning then.
    // Windows 10's own Direct3D 12 refuses the root signatures every translated shader uses (descriptor
    // heaps indexed directly); victory.exe then loads Microsoft's newer runtime (the D3D12 Agility SDK)
    // from a D3D12 folder beside it (apps\victory\src\agility.rs). `victory get-d3d12` fetches it.
    static class D3d12Check
    {
        static bool Windows10()
        {
            try
            {
                using (RegistryKey k = Registry.LocalMachine.OpenSubKey(@"SOFTWARE\Microsoft\Windows NT\CurrentVersion"))
                {
                    int build;
                    return k != null && int.TryParse(Convert.ToString(k.GetValue("CurrentBuildNumber", "")), out build) && build < 22000;
                }
            }
            catch (Exception) { return false; }
        }

        [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] static extern IntPtr GetModuleHandleW(string name);
        [DllImport("kernel32.dll", CharSet = CharSet.Ansi)] static extern IntPtr GetProcAddress(IntPtr module, string name);

        // Under Wine or Proton (its ntdll exports wine_get_version, as xmem.rs asks). Proton
        // says it is Windows 10, but its Direct3D 12 (vkd3d-proton) takes the root signatures
        // and reads no D3D12 folder, and the fetch needs Windows PowerShell and Microsoft's
        // signature check, which Wine has not: asking for it only stopped the start (#79).
        static bool Wine()
        {
            try
            {
                IntPtr ntdll = GetModuleHandleW("ntdll.dll");
                if (ntdll != IntPtr.Zero && GetProcAddress(ntdll, "wine_get_version") != IntPtr.Zero) return true;
                using (RegistryKey k = Registry.CurrentUser.OpenSubKey(@"Software\Wine")) { return k != null; }
            }
            catch (Exception) { return false; }
        }

        // True on Windows 10 (not Wine) while D3D12\D3D12Core.dll is not beside victory.exe.
        // VICTORY_D3D12_CHECK=0, in the launcher's environment or in Further switches (0.8.3 read only the
        // environment, though the notes named Further switches), skips the question: victory.exe then starts
        // with Windows' own.
        public static bool Missing(string here, Store store)
        {
            string set = store != null ? Settings.Extra(store, "VICTORY_D3D12_CHECK") : null;
            if (set == null) set = Environment.GetEnvironmentVariable("VICTORY_D3D12_CHECK");
            if (set != null && set.Trim() == "0") return false;
            return Windows10() && !Wine() && !File.Exists(Path.Combine(Path.Combine(here, "D3D12"), "D3D12Core.dll"));
        }

        // The launcher started on its own, away from its folder (opened from inside the zip,
        // which Windows unpacks one file at a time into a temporary folder): victory.exe is
        // not beside it, and neither is the D3D12 folder (#79, "victory.exe from the same
        // folder works").
        public static string Away(string here)
        {
            if (File.Exists(Path.Combine(here, "victory.exe"))) return null;
            return "victory.exe is not beside foxhound-Kestrel.exe (" + here + ").\n\n" +
                "Unpack the whole release zip into one folder first, then start foxhound-Kestrel.exe from there (not from inside the zip).";
        }

        public const string Question =
            "This is Windows 10. Its own Direct3D 12 refuses the root signatures the game's translated shaders need, and the game would stop at the start.\n\n" +
            "Microsoft's newer runtime (the D3D12 Agility SDK, D3D12Core.dll) takes them. Download it now from nuget.org (about 20 MB, once)?\n\n" +
            "It goes into the D3D12 folder beside victory.exe and is kept only when Microsoft signed it. It is Microsoft's, under Microsoft's licence (saved beside it).";
    }

    static class MemoryCheck
    {
        [StructLayout(LayoutKind.Sequential)]
        class Status
        {
            public uint Length = 64;
            public uint Load;
            public ulong TotalPhys, AvailPhys, TotalPageFile, AvailPageFile, TotalVirtual, AvailVirtual, AvailExtended;
        }

        [DllImport("kernel32.dll")] static extern bool GlobalMemoryStatusEx([In, Out] Status s);

        // RAM and page file at least, in GB.
        const double Needed = 52;

        // The PC's RAM in GB (0: not known).
        public static double RamGb()
        {
            Status s = new Status();
            return GlobalMemoryStatusEx(s) ? s.TotalPhys / 1073741824.0 : 0;
        }

        // Null when there is enough, else the warning's text.
        public static string Warning()
        {
            Status s = new Status();
            if (!GlobalMemoryStatusEx(s)) return null;
            double ram = s.TotalPhys / 1073741824.0;
            double most = MostPageFileGb();
            if (most < 0) return ManagedWarning(s, ram);
            if (ram + most >= Needed) return null;
            string file = most == 0 ? "no page file" : string.Format("a page file of at most {0:0} GB", most);
            return string.Format(
                "Windows can give programs at most {0:0} GB of memory on this PC: {1:0} GB of RAM and {2}.\n\n" +
                "While the game runs, the test PC uses about 48 GB of it. When Windows runs out, the game stops, often with \"Failed to allocate\".\n\n" +
                "Fix: Start, type \"View advanced system settings\", then Performance: Settings, Advanced, Virtual memory: Change. Tick \"Automatically manage paging file size for all drives\" (or set a maximum of at least {3:0} MB), then restart Windows.\n\n" +
                "Play anyway?",
                ram + most, ram, file, Math.Ceiling(Needed - ram) * 1024);
        }

        // For a page file whose size Windows manages: null when it can grow far enough, else the
        // warning's text. Windows grows such a file only as far as the drive's free space and its own
        // cap (three times the RAM or 4 GB, at most an eighth of the drive) let it. Issue #9: a PC with
        // 32 GB of RAM stood at a limit of 35 GB, 3.3 GB of it left, when the title stopped with
        // "Failed to allocate upload buffer" as its world loaded.
        static string ManagedWarning(Status s, double ram)
        {
            // (The commit limit less the RAM: the page files' present size.)
            return ManagedWarning(PagingFiles(), ram, Math.Max(0, (s.TotalPageFile - s.TotalPhys) / 1073741824.0), DriveGb);
        }

        // A drive's free space and size in GB, null when they cannot be read.
        static double[] DriveGb(string drive)
        {
            try
            {
                DriveInfo info = new DriveInfo(drive);
                return new double[] { info.AvailableFreeSpace / 1073741824.0, info.TotalSize / 1073741824.0 };
            }
            catch (Exception) { return null; }
        }

        // ManagedWarning for the page file entries `files`, `ram` and `now` GB of RAM and page files,
        // and drives as `readDrive` reads them (free space, size).
        static string ManagedWarning(string[] files, double ram, double now, Func<string, double[]> readDrive)
        {
            if (files == null) return null;
            List<string> drives = new List<string>();
            foreach (string f in files)
            {
                string[] p = f.Trim().Split(new char[] { ' ' }, StringSplitOptions.RemoveEmptyEntries);
                if (p.Length == 0) continue;
                long min = 0, max = 0;
                bool managed = p[0].StartsWith("?") || p.Length < 3
                    || (long.TryParse(p[1], out min) && long.TryParse(p[2], out max) && min == 0 && max == 0);
                if (!managed) return null;                                  // fixed and managed together: not judged
                if (!p[0].StartsWith("?") && (p[0].Length < 2 || p[0][1] != ':')) return null;
                string drive = p[0].StartsWith("?") ? (Environment.GetEnvironmentVariable("SystemDrive") ?? "C:") : p[0].Substring(0, 2);
                if (!drives.Contains(drive.ToUpperInvariant())) drives.Add(drive.ToUpperInvariant());
            }
            if (drives.Count == 0) return null;
            double free = 0, cap = 0;
            foreach (string d in drives)
            {
                double[] gb = readDrive(d);
                if (gb == null) return null;
                free += gb[0];
                cap += Math.Min(Math.Max(3 * ram, 4), gb[1] / 8);
            }
            double reach = ram + Math.Min(now + free, cap);
            if (reach >= Needed) return null;
            string where = string.Join(", ", drives.ToArray());
            // (Space freed helps only while Windows' own cap is far enough off.)
            bool byDisk = now + free < cap && ram + cap >= Needed;
            return string.Format(
                "Windows manages the page file's size, but it can grow only so far: Windows can give programs at most about {0:0} GB of memory on this PC ({1:0} GB of RAM, a page file of {2:0} GB now on {3}, {4}).\n\n" +
                "While the game runs, the test PC uses about 48 GB of it. When Windows runs out, the game stops, often with \"Failed to allocate\".\n\n" +
                "Fix: {5}, then restart Windows.\n\n" +
                "Play anyway?",
                reach, ram, now, where,
                byDisk ? string.Format("{0:0} GB free there", free) : string.Format("Windows grows it to at most {0:0} GB there", cap),
                byDisk
                    ? string.Format("free at least {0:0} GB on {1}, or put the page file on a drive with more free space (Start, type \"View advanced system settings\", then Performance: Settings, Advanced, Virtual memory: Change)", Math.Ceiling(Needed - reach), where)
                    : string.Format("set a page file of a fixed size instead (Start, type \"View advanced system settings\", then Performance: Settings, Advanced, Virtual memory: Change; untick \"Automatically manage\", choose \"Custom size\" with a maximum of at least {0:0} MB)", Math.Ceiling(Needed - ram) * 1024));
        }

        // The registry's page file entries ("path min max" in MB), null when they cannot be read.
        static string[] PagingFiles()
        {
            try
            {
                using (RegistryKey k = Registry.LocalMachine.OpenSubKey(@"SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management"))
                {
                    return k == null ? null : k.GetValue("PagingFiles") as string[];
                }
            }
            catch (Exception) { return null; }
        }

        // The most the page files may grow to, in GB: -1 when Windows manages a size (it grows as
        // needed, ManagedWarning) or the setting cannot be read.
        static double MostPageFileGb()
        {
            string[] files = PagingFiles();
            if (files == null) return -1;
            double sum = 0;
            foreach (string f in files)
            {
                string[] p = f.Trim().Split(new char[] { ' ' }, StringSplitOptions.RemoveEmptyEntries);
                if (p.Length == 0) continue;
                if (p[0].StartsWith("?") || p.Length < 3) return -1;    // managed by Windows
                long min, max;
                if (!long.TryParse(p[1], out min) || !long.TryParse(p[2], out max)) return -1;
                if (min == 0 && max == 0) return -1;                    // "System managed size"
                sum += max / 1024.0;
            }
            return sum;                                                 // 0: no page file
        }
    }

    // The graphics card a run uses, by the layer's rule: the first hardware adapter whose name holds
    // VICTORY_ADAPTER (a further switch or the environment), else the one with the most memory of its own.
    // The choice is DXGI's: the registry's figure for an integrated GPU can be larger than a graphics
    // card's (issue #14). The size is the registry's for the chosen card where it has one.
    class Card
    {
        public string Name = "";
        public double Gb;   // 0: not found
        public bool Nvidia { get { return Name.IndexOf("NVIDIA", StringComparison.OrdinalIgnoreCase) >= 0; } }
        // DLSS Multi Frame Generation (3x to 6x): GeForce RTX 50 cards.
        public bool Rtx50 { get { return Nvidia && System.Text.RegularExpressions.Regex.IsMatch(Name, @"RTX\s*50\d\d"); } }
        public bool Amd { get { return Name.IndexOf("AMD", StringComparison.OrdinalIgnoreCase) >= 0 || Name.IndexOf("Radeon", StringComparison.OrdinalIgnoreCase) >= 0; } }

        public static Card Detect()
        {
            string named = Environment.GetEnvironmentVariable("VICTORY_ADAPTER") ?? "";
            foreach (string raw in Store.Load().Get("extra", "").Split('\n'))
            {
                string line = raw.Trim();
                int eq = line.IndexOf('=');
                if (eq <= 0 || line.StartsWith("#")) continue;
                string key = line.Substring(0, eq).Trim().ToUpperInvariant();
                if (key == "VICTORY_ADAPTER" || key == "ADAPTER") named = line.Substring(eq + 1).Trim();
            }
            named = named.Trim();
            Card best = new Card();
            try
            {
                Guid iid = typeof(IDxgiFactory1).GUID;
                IDxgiFactory1 factory;
                if (Native.CreateDXGIFactory1(ref iid, out factory) == 0 && factory != null)
                {
                    long most = -1;
                    for (uint i = 0; i < 64; i++)
                    {
                        IDxgiAdapter1 a;
                        if (factory.EnumAdapters1(i, out a) != 0 || a == null) break;
                        DxgiAdapterDesc1 d;
                        int hr = a.GetDesc1(out d);
                        Marshal.ReleaseComObject(a);
                        if (hr != 0 || (d.Flags & 2) != 0) continue;   // 2: the software adapter
                        long own = (long)d.DedicatedVideoMemory.ToUInt64();
                        string name = (d.Description ?? "").Trim();
                        if (named.Length > 0 && name.IndexOf(named, StringComparison.OrdinalIgnoreCase) >= 0) { best.Name = name; best.Gb = own / 1073741824.0; break; }
                        if (own > most) { most = own; best.Name = name; best.Gb = own / 1073741824.0; }
                    }
                    Marshal.ReleaseComObject(factory);
                }
            }
            catch (Exception) { }
            if (best.Name.Length == 0) return FromRegistry(null);
            Card listed = FromRegistry(best.Name);
            if (listed.Gb > 0) best.Gb = listed.Gb;
            return best;
        }

        // The registry's cards: the one named (null: the one with the most memory).
        static Card FromRegistry(string only)
        {
            Card best = new Card();
            try
            {
                using (RegistryKey cls = Registry.LocalMachine.OpenSubKey(@"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}"))
                {
                    if (cls == null) return best;
                    foreach (string sub in cls.GetSubKeyNames())
                    {
                        try
                        {
                            using (RegistryKey k = cls.OpenSubKey(sub))
                            {
                                if (k == null) continue;
                                object size = k.GetValue("HardwareInformation.qwMemorySize");
                                object name = k.GetValue("DriverDesc");
                                if (size == null || name == null) continue;
                                if (only != null && !string.Equals(name.ToString().Trim(), only, StringComparison.OrdinalIgnoreCase)) continue;
                                double gb = Convert.ToInt64(size) / 1073741824.0;
                                if (gb > best.Gb) { best.Gb = gb; best.Name = name.ToString(); }
                            }
                        }
                        catch (Exception) { }   // subkeys this user may not open
                    }
                }
            }
            catch (Exception) { }
            return best;
        }
    }

    class Opt
    {
        public string Group, Key, Label, Otherwise, Hint;
        public string[] Values, Names;
        public bool Live;   // takes effect at once, in a running game
        public Opt(string group, string key, string label, bool live, string otherwise, string[] values, string[] names, string hint)
        {
            Group = group; Key = key; Label = label; Live = live; Otherwise = otherwise; Values = values; Names = names; Hint = hint;
        }

        public string NameOf(string value)
        {
            int i = Array.IndexOf(Values, value);
            return i < 0 ? value : Names[i];
        }
    }

    // What `victory title-profile status` answered: its line that starts with "PROFILE " (docs/title-profile-format.md).
    //   PROFILE loaded <folder> | groups=<a,b> | tables=ok|missing:<names> | roles=<n>/<N> | bcpack=ok|missing | file=<file>
    //           [ | exe=differs][ | others=<files>]
    //   PROFILE not-loaded | searched=<folder>;<folder> | bcpack=ok|missing
    //   PROFILE refused <why> | <file>
    // The profile's groups decide what the launcher passes: a 1440p-tall output needs native_output and scene_scale, DLSS
    // and FSR upscaling the upscaler route (upscaler_path and scene_scale), a frame rate above 30 frame_rate. Any loaded
    // profile brings the shader roles: the light estimate, the water's leave-out and the fixes made by shader.
    class ProfileStatus
    {
        public string State = "unknown";   // loaded, not-loaded, refused, error; unknown: not asked yet
        public string Folder = "", File = "", Why = "", Tables = "", Roles = "", Bcpack = "", Line = "";
        public string[] Groups = new string[0], Searched = new string[0], Others = new string[0];
        public bool ExeDiffers;

        public bool Loaded { get { return State == "loaded"; } }
        // (A profile of another copy of the executable loads without its patch groups: run.rs clears them.)
        public bool Has(string group) { return Loaded && !ExeDiffers && Array.IndexOf(Groups, group) >= 0; }
        public bool Output { get { return Has("native_output") && Has("scene_scale"); } }
        public bool Upscaler { get { return Has("upscaler_path") && Has("scene_scale"); } }
        public bool FrameRate { get { return Has("frame_rate"); } }
        // At 1440p the game's HUD and menus keep the console's 4K layout, scaled to the picture (newer profiles).
        public bool Canvas { get { return Has("interface_canvas"); } }

        public static ProfileStatus Parse(string answer)
        {
            ProfileStatus p = new ProfileStatus();
            p.Line = (answer ?? "").Trim();
            if (!p.Line.StartsWith("PROFILE ", StringComparison.Ordinal))
            {
                p.State = "error";
                p.Why = p.Line.Length > 0 ? p.Line : "victory.exe gave no answer";
                return p;
            }
            string[] parts = p.Line.Substring(8).Split(new string[] { " | " }, StringSplitOptions.None);
            string head = parts[0].Trim();
            int space = head.IndexOf(' ');
            p.State = space < 0 ? head : head.Substring(0, space);
            string rest = space < 0 ? "" : head.Substring(space + 1).Trim();
            int first = 1;
            if (p.State == "loaded") p.Folder = rest;
            else if (p.State == "refused") { p.Why = rest; if (parts.Length > 1) p.File = parts[1].Trim(); first = 2; }
            else if (p.State != "not-loaded") { p.State = "error"; p.Why = p.Line; return p; }
            for (int i = first; i < parts.Length; i++)
            {
                string f = parts[i].Trim();
                int eq = f.IndexOf('=');
                if (eq <= 0) continue;
                string k = f.Substring(0, eq), v = f.Substring(eq + 1);
                if (k == "groups") p.Groups = v.Split(new char[] { ',' }, StringSplitOptions.RemoveEmptyEntries);
                else if (k == "tables") p.Tables = v;
                else if (k == "roles") p.Roles = v;
                else if (k == "bcpack") p.Bcpack = v;
                else if (k == "file") p.File = v;
                else if (k == "exe") p.ExeDiffers = v == "differs";
                else if (k == "searched") p.Searched = v.Split(new char[] { ';' }, StringSplitOptions.RemoveEmptyEntries);
                else if (k == "others") p.Others = v.Split(new char[] { ';' }, StringSplitOptions.RemoveEmptyEntries);
            }
            return p;
        }

        public const string Needed = "Needs the title profile";

        // Why a choice that needs the profile's `part` cannot apply now, or null.
        public string Why_(string part)
        {
            if (!Loaded) return Needed;
            if (ExeDiffers) return "The title profile is for another copy of the game's .exe";
            return "The title profile has no " + part + " part";
        }

        // For the header of a run's log.
        public string Summary()
        {
            if (Loaded)
                return "loaded " + Folder + " (groups " + (Groups.Length > 0 ? string.Join(",", Groups) : "none") + "; tables " + Tables + "; roles " + Roles +
                    "; bcpack " + Bcpack + (ExeDiffers ? "; for another copy of the exe" : "") + ")";
            if (State == "not-loaded") return "not loaded (bcpack " + Bcpack + "; searched " + string.Join(";", Searched) + ")";
            if (State == "refused") return "refused: " + Why + " (" + File + ")";
            return State + (Why.Length > 0 ? ": " + Why : "");
        }
    }

    static class Settings
    {
        // Hardware ray tracing: the "Ray tracing" row's third choice, hidden (and not passed on) until its release.
        // (static readonly, not const: a const false here makes the compiler warn of unreachable choices.)
        public static readonly bool HwRtShown = false;

        // The title profile for the chosen game, as last asked (MainForm.CheckProfile). Choices that need it are
        // greyed or marked with the reason, are not passed while it is missing, and Play says which.
        public static ProfileStatus Profile = new ProfileStatus();

        public static Opt[] Options(Card card)
        {
            string cardText = card.Gb > 0 ? string.Format("{0}, {1:0.#} GB", card.Name, card.Gb) : "not found";
            // Only limits under the card's own memory: one at or above it changes nothing.
            List<string> vramValues = new List<string> { "auto" }, vramNames = new List<string> { "Auto (what Windows gives; card: " + cardText + ")" };
            foreach (int gb in new int[] { 6, 8, 10, 12, 16, 20, 24 })
                if (VramOffered(card, gb)) { vramValues.Add(gb.ToString()); vramNames.Add(gb + " GB"); }
            bool smallForRt = card.Gb > 0 && card.Gb < 12;
            return new Opt[] {
                new Opt("Picture", "resolution", "Resolution", false, "1440",
                    new string[] { "1080", "1440", "3440", "4k" },
                    new string[] { "1080p class: Series S profile (lightest)", "1440p: Series X profile (tested)", "3440x1440 ultrawide: Series X profile", "4K: Series X profile (the game's own output)" },
                    "The console the game is told it runs on, and the size of its picture. Series S: the game's own low-resolution scene, the lightest on the card's memory; for cards under 12 GB. 1440p on the Series X profile is the tested choice. 1440p and 3440x1440 need the title profile: without it the Series X profile runs at the game's own 4K output, with no upscaling, which is heavier. At 1440p the HUD and menus keep their console size (also on a 1080p monitor, where the picture is scaled down) with the profile handed out with this version; an older profile draws them larger. 3440x1440 is for one 3440x1440 display, with DLSS on. 4K is the Series X profile's own output (its scene stays 1440p unless DLSS or FSR sets it)."),
                new Opt("Picture", "display", "Display", false, "fullscreen",
                    new string[] { "fullscreen", "borderless", "windowed" },
                    new string[] { "Fullscreen (black bars as needed)", "Borderless window", "Window with a title bar (shows fps)" },
                    "How the game's window is shown (the game sets it when it starts). Fullscreen keeps the picture's aspect ratio with black bars when the monitor differs (not with FSR frame generation: the picture is stretched to the monitor then), and scales a picture larger than the monitor down to it; the 3440x1440 ultrawide resolution keeps its wide output. Fullscreen draws at the monitor's own pixels on a scaled desktop. Exclusive fullscreen is not available."),
                new Opt("Picture", "dlss", "DLSS", false, "balanced",
                    new string[] { "off", "dlaa", "quality", "balanced", "performance", "ultraperformance" },
                    new string[] { "Off (the game's own upscaling)", "DLAA (scene at full size; known fault: white blocks low in the picture)", "Quality (scene at 67%)", "Balanced (scene at 58%)", "Performance (scene at 50%)", "Ultra Performance (scene at 33%)" },
                    "NVIDIA RTX cards: the scene is drawn smaller and DLSS makes the full picture from it. Needs the title profile and the folder of NVIDIA's Streamline SDK (Folders, below; NVIDIA's licence does not let it be shipped here). A smaller scene is less work for the card; where the processor is the limit it changes nothing."),
                new Opt("Picture", "fsr", "FSR upscaling", false, "off",
                    new string[] { "off", "auto", "3" },
                    new string[] { "Off", "FSR (FSR 4 where the driver offers it, else FSR 3.1)", "FSR 3.1" },
                    "AMD FSR makes the full picture from a smaller scene, on any card, when DLSS is off (the layer runs one or the other). FSR 4 runs only where AMD's driver offers it (Radeon RX 9000 with a current driver); elsewhere FSR 3.1 runs and the log says which. Needs the title profile and AMD's amd_fidelityfx_upscaler_dx12.dll (from AMD's FidelityFX SDK, not shipped here) in the FidelityFX folder (Folders, below). \"FSR quality\" sets the scene's size."),
                new Opt("Picture", "fsr_mode", "FSR quality", false, "quality",
                    new string[] { "quality", "balanced", "performance", "ultraperformance" },
                    new string[] { "Quality (scene at 67%)", "Balanced (scene at 58%)", "Performance (scene at 50%)", "Ultra Performance (scene at 33%)" },
                    "The size of the scene FSR upscaling starts from (0.8.3 always used Quality). Smaller is faster and softer."),
                new Opt("Picture", "framegen", "Frame generation", false, "0",
                    card.Rtx50 ? new string[] { "0", "1", "3", "4", "5", "6", "fsr", "lossless" } : new string[] { "0", "1", "fsr", "lossless" },
                    card.Rtx50
                        ? new string[] { "Off", "DLSS 2x (needs DLSS)", "DLSS 3x (Multi Frame Generation, untested)", "DLSS 4x (Multi Frame Generation, untested)", "DLSS 5x (Multi Frame Generation, untested)", "DLSS 6x (Multi Frame Generation, untested)", "AMD FSR 3, 2x (needs DLSS or FSR upscaling)", "Lossless Scaling (start it yourself)" }
                        : new string[] { "Off", "DLSS 2x (RTX 40 or later, needs DLSS)", "AMD FSR, 2x (needs DLSS or FSR upscaling)", "Lossless Scaling (start it yourself)" },
                    "Frames made between the game's own: smoother, not more responsive; best from a steady 30 fps. " +
                    "DLSS Frame Generation (RTX 40 or later) needs DLSS on, hardware-accelerated GPU scheduling in Windows, and full screen (in a window it shows no extra frames). 3x to 6x (RTX 50 only) are DLSS Multi Frame Generation, not tested here; the game asks for no more than the card and driver report. " +
                    "AMD FSR frame generation (FSR 4 where AMD's driver offers it, on Radeon RX 9000; FSR 3 elsewhere, and the log says which): any card; it is fed by DLSS (not DLAA) or FSR upscaling, so one of them must be on. Needs amd_fidelityfx_loader_dx12.dll and amd_fidelityfx_framegeneration_dx12.dll (AMD's FidelityFX SDK) in the FidelityFX folder. On the development PC: about 27 rendered and 54 shown a second, with artefacts where frames differ most (rain, hard edges, thin details); with DLSS Quality the whole PC froze after a few minutes of busy play, with Balanced not in 14 minutes. " +
                    "Lossless Scaling: the game is set up for the Lossless Scaling app's frame generation, which you start yourself (LSFG, X2 or Adaptive, then Scale and click the game): a window, DLSS Frame Generation off, frames shown at the next refresh. It sees the finished picture, so the interface and small bright details can smear, and it shares the card with the game. " +
                    "DLSS and FSR frame generation need the title profile (DLSS and FSR upscaling do)."),
                new Opt("Picture", "fg_min", "Frame generation under 30 fps", false, "on",
                    new string[] { "on", "30" },
                    new string[] { "Keep it on", "Turn it off while the game runs under 30 fps" },
                    "By default frame generation runs whenever it is on. With the second choice it is held off while the game's own frames come under a steady 30 a second (a generated frame between two slow ones is shown late) and comes back when 30 holds again; the log says each switch."),
                new Opt("Light and water", "ambient", "Dark areas", false, "0.8",
                    new string[] { "0.6", "0.8", "1.0", "1.3", "1.6" },
                    new string[] { "Darker (0.6)", "As tested (0.8)", "Brighter (1.0)", "Bright (1.3)", "Brightest (1.6)" },
                    "While ray tracing is off, an estimate stands in for the light that reaches rooms and shadows indirectly. This is the share of that estimate that is used; a higher value lifts dark rooms and shadows. The estimate needs the title profile (it finds the game's light passes by it): without it the game's own light runs with nothing to stop its rays, lit rooms and places flood with white glare, and this row does nothing."),
                new Opt("Light and water", "water", "Water", false, "light",
                    new string[] { "light", "nopatches" },
                    new string[] { "With its light (dark patches can show)", "No dark patches (darker water, faster)" },
                    "The water's see-through light is made tile by tile by two of the game's programs whose translation for NVIDIA cards can leave some tiles black: dark patches around people and floating objects. Leaving them out removes every patch and about 15 ms of the card's work a frame in water scenes, and the water looks darker and bluer. Needs the title profile, which names the two programs."),
                // One row, so software and hardware ray tracing exclude each other; "hardware" is listed only with HwRtShown.
                new Opt("Light and water", "rt", "Ray tracing", false, "off",
                    HwRtShown ? new string[] { "off", "software", "hardware" } : new string[] { "off", "software" },
                    HwRtShown
                        ? new string[] { "Off", smallForRt ? "Software, experimental (up to 4 GB more card memory)" : "Software, experimental (costs frame rate)", "Hardware, experimental (cards with ray-tracing hardware)" }
                        : new string[] { "Off", smallForRt ? "Software, experimental (up to 4 GB more card memory)" : "Software, experimental (costs frame rate)" },
                    "Experimental, off by default. Off: an estimate lights rooms and shadows (\"Dark areas\"; it needs the title profile). Software: the game's own ray-traced light (rooms lit by what bounces in, light probes, shadows of its lights) runs as translated programs on any card, with no ray-tracing hardware used. It can cost a lot of frame rate (tens of milliseconds a frame on some cards). While it is on, \"Dark areas\" has no effect. It also places up to 4 GB more on the card for the game's memory as its shaders read it; on a card under 12 GB that can overflow into the PC's memory, which is slower. Changing this setting makes the shaders go through again once, so the next start takes longer. Known: moving objects can show wrong shadows or light for a moment." +
                    (HwRtShown ? " Hardware: the game's ray-tracing structures are built by the card's own ray-tracing hardware instead (a card with DXR tier 1.1 and shader model 6.5; on another card it stays off and the log says why). Software and Hardware are one setting, so only one of them runs." : "")),
                new Opt("Performance", "fps", "Frame rate", false, "title",
                    new string[] { "title", "40", "60", "none" },
                    new string[] { "30 fps (the game's own)", "40 fps (experimental)", "60 fps (up to 60; uneven in busy scenes)", "No limit (experimental)" },
                    "The rate the game is told to run at (its own setting is 30; its frame time, its limiter and its simulation step follow, so the game is not faster, only smoother). 40, 60 and No limit need the title profile, whose frame-rate part tells the game the rate. The layer needs about 26 ms a frame in gameplay on the tested PC, so 40 is near what it reaches and 60 is not reached yet. No limit: frames come as fast as they are made; useful only where that is faster than 60. Frame generation doubles what is shown. Experimental: with 60 fps and DLSS two runs stopped where the world first loads (\"Failed to allocate upload buffer\", issue #9)."),
                new Opt("Performance", "vram", "VRAM limit", false, "auto",
                    vramValues.ToArray(), vramNames.ToArray(),
                    "The most of the card's memory the layer plans with. Auto: the budget Windows reports. Only limits under this card's memory are listed: one at or above it changes nothing. A lower limit leaves memory to other programs. The tested setup uses 11.6 GB at 1440p; under 12 GB choose the Series S profile."),
                new Opt("Performance", "textures", "Texture loading", false, "auto",
                    new string[] { "auto", "sharp", "ondemand" },
                    new string[] { "Auto (all detail)", "All detail loaded (sharp)", "Detail on demand (experimental)" },
                    "All detail loaded: every texture level the game shows is put on the card. Detail on demand (experimental): large textures the card can split into tiles get their levels as they are needed; every other texture is loaded as with All detail. It saves memory only when the log line \"levels on demand\" counts textures made so; on a full card those textures stay blurry or missing (Series S test at 6 GB). Auto: all detail on every card."),
                new Opt("Performance", "pc_memory", "PC memory", false, "normal",
                    new string[] { "normal", "save" },
                    new string[] { "Normal", "Save PC memory (16 GB PCs, experimental)" },
                    "For PCs with 16 GB of RAM. The layer's views of the game's memory are made 1 MB apart instead of 4 MB, their unused ends trimmed, and read without a shared lock (VICTORY_WINDOW_KB=1024, WINDOW_TAILS=1, LOOSE_READ=1 and STREAM_BOUND=1). 0.8.3 turned the first two on for every PC with 16 GB or less, which was never measured as it shipped; here they are one choice, and still an experiment. On a 16 GB laptop the first two took the views from 3.4 to 2.6 GB."),
                new Opt("Performance", "priority", "Process priority", true, "normal",
                    new string[] { "normal", "above", "high" },
                    new string[] { "Normal", "Above normal", "High" },
                    "The priority Windows gives the game's process. Changes at once. Higher can steady frame times when other programs are busy."),
                new Opt("Game", "profile", "Player (saves)", false, "1",
                    new string[] { "1", "2", "3", "4" },
                    new string[] { "Player 1 (the saves so far)", "Player 2", "Player 3", "Player 4" },
                    "Separate players on one PC: each has its own saves and game settings (a data folder of its own under %LOCALAPPDATA%\\victory) and its own name in the game (Player, Player 2, ...). Player 1 is the folder every earlier version used."),
                new Opt("Game", "pads", "PlayStation pads", false, "direct",
                    new string[] { "direct", "windows" },
                    new string[] { "Read directly (USB and Bluetooth)", "Only through Windows (Steam Input, DS4Windows)" },
                    "A DualSense or DualShock 4 is read directly, by cable or Bluetooth, with no other program needed. Choose \"Only through Windows\" when Steam Input, DS4Windows or a similar program already turns the pad into an Xbox one (the pad would otherwise be read twice), or when its buttons come out wrong."),
                new Opt("On screen and diagnostics", "fps_counter", "Frame-rate counter", false, "off",
                    new string[] { "off", "on" },
                    new string[] { "Off", "On (a corner of the picture)" },
                    "A small frame-rate figure in a corner of the picture (the top left; the top right while the statistics box is shown). With frame generation a second line shows the frames shown. Under 1 fps it shows one decimal, and while pipelines are being made a line counts them. \"Statistics on screen\" shows it too."),
                new Opt("On screen and diagnostics", "stats", "Statistics on screen", false, "off",
                    new string[] { "off", "on" },
                    new string[] { "Off", "On (frame rate, memory; F3 hides and shows)" },
                    "A small box in the upper left corner of the picture: frames per second, the longest frame, draws, the card's and the PC's memory in use. For comparing settings and for screenshots in reports. F3 hides and shows the box while playing."),
                new Opt("On screen and diagnostics", "build", "Layer build", false, "release",
                    new string[] { "release", "diag" },
                    new string[] { "Release", "Diagnostics (slower; F2 saves the frame)" },
                    "Diagnostics: for finding faults. Needs victory-diag.exe beside the launcher (built from the source with the diagnostics feature; not in the release). While playing, F2 saves the frame being drawn, with everything needed to look at it later, under %LOCALAPPDATA%\\foxhound\\captures (several GB each)."),
                new Opt("On screen and diagnostics", "log", "Log", false, "full",
                    new string[] { "full", "warn" },
                    new string[] { "Full (for bug reports)", "Warnings only" },
                    "What a run writes to its log file (about 50 MB an hour when full; the last 8 logs are kept). The title profile's state is written either way."),
            };
        }

        // Whether a VRAM limit of `gb` is offered for this card: under its own memory (all, when it is not known).
        public static bool VramOffered(Card card, double gb) { return card.Gb <= 0 || gb < card.Gb - 0.25; }

        // The switch set tested on a 12 GB RTX card (see scripts\play-kestrel.ps1 for what each is).
        // Extends foxhound v0.8.3.5 with the foxhound-Kestrel submission, write-watch, pool, and dual-CCD defaults.
        static readonly string[] Base = {
            "VICTORY_THIN=1", "VICTORY_JOIN_PARTS=8", "VICTORY_RELAY=2", "VICTORY_RELAY_COPY=1", "VICTORY_WIDE_BACK=1",
            "VICTORY_CARD_REHASH_RUNS=1", "VICTORY_JOIN_COPIES=1", "VICTORY_CARD_STEPS=2",
            "VICTORY_CARD_BUFFERS_MIN_KB=64", "VICTORY_INDIRECT_WINDOW=1", "VICTORY_INDIRECT_BATCH=4", "VICTORY_UPLOAD_AHEAD=1",
            "VICTORY_SHOW_AFTER=1", "VICTORY_MAP_THREADS=1", "VICTORY_WC_NO_BACK=1", "VICTORY_WC_NO_BACK_MIN_KB=1024",
            "VICTORY_SOFT_VIEWS=copies", "VICTORY_TEXTURE_POOL=1", "VICTORY_RIPE_BLOCKS=0", "VICTORY_TEXTURE_NO_WAIT=1",
            "VICTORY_TEXTURE_CATCHUP=0", "VICTORY_LEVELS_ON_DEMAND=0", "VICTORY_PRELUDE_UPLOADS=1",
            "VICTORY_SHOW_NEW_LATER=1", "VICTORY_POOL_SMALL=1", "VICTORY_POOL_SMALL_APART=1",
            "VICTORY_TABLED_REREAD=1", "VICTORY_QUEUE_HOST_TEXTURES=0",
            "VICTORY_REPACK=1", "VICTORY_RELEASE_STALE_SLOTS=1", "VICTORY_MERGE_FILLS=1", "VICTORY_ALIAS_DIRECT=1",
            // A frame's texture passes within 8 ms together; helpers woken at each submission's start (PR #13).
            "VICTORY_TEXSPK_PASS_MS=8", "VICTORY_PASSES_HOT=1",
            // Submissions prepared while the one before is sent, the write watch asked beside the first steps,
            // card steps' slots on the sender.
            "VICTORY_SUBMIT_SPLIT=1", "VICTORY_ASK_FIRST=1", "VICTORY_OFF_LINE=1",
            // Write faults open guarded blocks without the guards' lock (issue #8).
            "VICTORY_FAULT_UNLOCKED=1",
            // Stores of the title's into guarded memory done beside the guard, and blocks written again and again
            // left open for 50 ms.
            "VICTORY_STORE_BESIDE=1", "VICTORY_GUARD_HOT=50",
            "VICTORY_HEAP_SYNC_FIRST=1", "VICTORY_SYNC_IN_PLACE=1", "VICTORY_SPANS_QUICK=1", "VICTORY_SYNC_FINE=1",
            "VICTORY_HEAP_SYNC_AT_SUBMIT=1", "VICTORY_INDEX_HEAP_SPANS=1", "VICTORY_HELPER_PRIORITY=1",
            "VICTORY_AMBIENT=0.8", "VICTORY_AMBIENT_AIR=1.5", "VICTORY_AMBIENT_SPECULAR=1",
            "VICTORY_AMBIENT_MOST=2", "VICTORY_REFLECT_MOST=0.5", "VICTORY_AMBIENT_ALPHA=4",
            "VICTORY_NAN_GUARD=1", "VICTORY_STATIC_SAMPLERS_LINEAR=profile",
            "VICTORY_EARLY_DEPTH=1", "VICTORY_PIPELINE_BOOK=1",
            // Scoped copy invalidation, cached window lookups, 16 MiB memory sections, copy-back off.
            "VICTORY_COPY_SCOPED=1", "VICTORY_QUICK_FIND_WINDOWS=1", "VICTORY_SECTION_MB=16", "VICTORY_COPY_BACK=0",
            // foxhound-Kestrel performance pack: guarded placed reads, pooled write-back scratch, 4 KiB guard pages,
            // tighter watch range coalescing, card steps off submit lane, texture rehash backoff, lock-free
            // journal mirror, and soft dual-CCD placement (no-op on single-CCD / hybrid CPUs).
            "VICTORY_PLACED_READS=1", "VICTORY_SCRATCH_PLACED=1",
            "VICTORY_GUARD_PAGES=1", "VICTORY_GUARD_PAGES_HOT_MS=50",
            "VICTORY_ASK_NEAR=1", "VICTORY_CARD_STEPS_ASIDE=1",
            "VICTORY_TEXTURE_TURN_MAX=64", "VICTORY_CARD_ALL=1",
            "VICTORY_JOURNAL_MIRROR=1", "VICTORY_DUAL_CCD=1",
            // v0.8.3.7 pack: window room, sliced texture sweeps, driver cache eviction from working set,
            // late-fence optimization, and verified DXIL shader passes (MASKED + LICM + mask recipes).
            "VICTORY_WINDOW_ROOM=1", "VICTORY_TEXTURE_SWEEP_STEPS=1", "VICTORY_CACHE_FILES=1",
            "VICTORY_LATE_FENCE=1", "VICTORY_SHADER_OPT=447", "VICTORY_MASK_RECIPES=1",
        };

        // Switches the launcher's own process may carry (set in Windows) that it hands on: Info() strips every other
        // VICTORY_ variable of its own, so these reach the status check and the run alike. Further switches still win.
        static readonly string[] Inherited = { "VICTORY_TITLE_PROFILE_DIR", "VICTORY_BCPACK_TABLES", "VICTORY_PROFILE_ANY_EXE", "VICTORY_TITLE_PROFILE" };

        // Switches that do not change a shader's translation: left out of the stamp that decides
        // whether the shaders are gone through again. (VICTORY_BVH_BUILDER is not among them: the
        // shadow rays are translated by it, and the shader cache keys on it. Nor is VICTORY_HW_RT: its ray
        // queries are to be translated in. So a change of the "Ray tracing" row goes through the shaders again.)
        public static readonly string[] NotOfShaders = {
            "VICTORY_DLSS", "VICTORY_DLSS_MODE", "VICTORY_DLSS_PRESET", "VICTORY_FRAMEGEN", "VICTORY_STREAMLINE_DIR", "VICTORY_FIDELITYFX_DIR", "VICTORY_VRAM_BUDGET_MB",
            "VICTORY_FRAME_INTERVAL_MS", "VICTORY_RECORD", "VICTORY_LOG", "VICTORY_GAME_DIR", "VICTORY_LEVELS_ON_DEMAND", "VICTORY_RIPE_BLOCKS",
            "VICTORY_AMBIENT", "VICTORY_AMBIENT_AIR", "VICTORY_AMBIENT_SPECULAR", "VICTORY_AMBIENT_FLOOR", "VICTORY_AMBIENT_SPECULAR_LAYERS", "VICTORY_DISPLAY", "VICTORY_LAUNCHER_KEYS", "VICTORY_CONTROLS_FILE",
            "VICTORY_PLACED_ORDER", "VICTORY_MAX_STEP_MS", "VICTORY_FRAMEGEN_FRAMES", "VICTORY_DATA_DIR", "VICTORY_GAMERTAG", "VICTORY_TEARING", "VICTORY_FSR_FRAMEGEN", "VICTORY_LEAVE_OUT", "VICTORY_LEAVE_OUT_PROFILE", "VICTORY_MAP_ONCE", "VICTORY_HELPER_PRIORITY", "VICTORY_FG_RECT", "VICTORY_FG_BARS_CLEAR", "VICTORY_BCPACK_SAMPLES", "VICTORY_WATER_LEAVE_OUT", "VICTORY_TITLE_EXE", "VICTORY_BCPACK_TABLES",
            "VICTORY_COMMIT_GROWTH",
            "VICTORY_MESH_ONE_DIM",
            "VICTORY_HID_PADS", "VICTORY_FRAMEGEN_RESERVE_MB", "VICTORY_PANEL", "VICTORY_MEMORY_MAP", "VICTORY_DLSS_SHED",
            "VICTORY_SPARE_WARM_MB", "VICTORY_LOW_SPARE_MB", "VICTORY_TITLE_SPARE_MB",
            "VICTORY_NEUTRAL_PENDING", "VICTORY_FPS_SCALE", "VICTORY_INTERFACE_CANVAS",
            "VICTORY_AMBIENT_FILTER",
            "VICTORY_FSR_UPSCALE", "VICTORY_FSR_SHARPNESS", "VICTORY_FSR_VERSION", "VICTORY_FSR_FRAMEGEN_VERSION", "VICTORY_FRAMEGEN_MIN_FPS",
            "VICTORY_DSTORAGE_LOG", "VICTORY_DSTORAGE_LOG_MEM_KB", "VICTORY_DSTORAGE_TRACE", "VICTORY_DSTORAGE_WORKERS", "VICTORY_DSTORAGE_PRIORITY",
            "VICTORY_DSTORAGE_IO", "VICTORY_DSTORAGE_HALF", "VICTORY_DSTORAGE_RETRIES", "VICTORY_DSTORAGE_STAGING_MB", "VICTORY_CARD_ROOM_FOR_TARGETS_MADE_MB", "VICTORY_CARD_ROOM_FOR_TARGETS_AFTER_MB", "VICTORY_WINDOW_KB", "VICTORY_WINDOW_TAILS", "VICTORY_ASK_NEAR", "VICTORY_LIST_UPLOAD_FLOOR", "VICTORY_FILE_BUFFERED", "VICTORY_FIT_BARS", "VICTORY_FIT_AS", "VICTORY_QUERY_COUNT", "VICTORY_WARM_BAD_SKIP", "VICTORY_MARK_KEY",
            "VICTORY_STALE_TEXTURES", "VICTORY_FLIP_REQUEUE", "VICTORY_TEXTURE_LOOK_MS", "VICTORY_NEUTRAL_ALPHA", "VICTORY_QUERIES",
            "VICTORY_CARD_STEPS_ASIDE",
            "VICTORY_KEEP_SHOWN", "VICTORY_PRESSURE_RELATIVE", "VICTORY_QUEUE_SNAPSHOT", "VICTORY_TEXTURE_STAGE_MS",
            // Host-only switches: toggling one for an A/B no longer sends the shaders through again.
            "VICTORY_PLACED_WAIT", "VICTORY_PLACED_READS", "VICTORY_FPS_OVERLAY", "VICTORY_GPU_RO_SKIP", "VICTORY_GPU_RO_GUARD",
            "VICTORY_CARD_WORDS_KEPT", "VICTORY_JOIN_COPIES", "VICTORY_CARD_STEPS", "VICTORY_LOOSE_READ", "VICTORY_STREAM_BOUND", "VICTORY_PAGE_REUSE",
            "VICTORY_PIPELINE_WAIT_MS", "VICTORY_PIPELINE_WAIT_ALL", "VICTORY_SCREEN_WAIT_MS", "VICTORY_COMPUTE_WAIT_MS", "VICTORY_PIPELINE_FRAME_CAP_MS",
            "VICTORY_PIPELINE_REWAIT", "VICTORY_FACE_SHAPES_WAIT_MS", "VICTORY_PIPELINE_JOURNAL", "VICTORY_BCPACK_NEUTRAL", "VICTORY_D3D12_CHECK",
            "VICTORY_LAUNCHER_DIR",
            "VICTORY_RT_WALKS", "VICTORY_AMBIENT_SHAPE", "VICTORY_STREAMLINE_NO_ROUTE", "VICTORY_DPI_AWARE", "VICTORY_DISPLAY_MODE",
            "VICTORY_SCRATCH_PLACED", "VICTORY_GUARD_PAGES", "VICTORY_GUARD_PAGES_HOT_MS", "VICTORY_TEXTURE_TURN_MAX",
            "VICTORY_CARD_ALL", "VICTORY_JOURNAL_MIRROR", "VICTORY_DUAL_CCD", "VICTORY_COPY_SCOPED",
            "VICTORY_QUICK_FIND_WINDOWS", "VICTORY_SECTION_MB", "VICTORY_COPY_BACK", "VICTORY_REPACK",
            "VICTORY_RELEASE_STALE_SLOTS", "VICTORY_MERGE_FILLS", "VICTORY_ALIAS_DIRECT", "VICTORY_INDEX_HEAP_SPANS",
            "VICTORY_SLOW_FRAMES", "VICTORY_RT_RESOLVE",
            "VICTORY_POOL_SMALL_APART", "VICTORY_WINDOW_ROOM", "VICTORY_TEXTURE_SWEEP_STEPS",
            "VICTORY_CACHE_FILES", "VICTORY_LATE_FENCE",
        };

        public static bool SeriesS(Store s) { return s.Get("resolution", "1440") == "1080"; }

        public static readonly string CaptureDir = Path.Combine(Store.Dir, "captures");

        public static bool DiagThere() { return File.Exists(Path.Combine(Path.GetDirectoryName(Application.ExecutablePath), "victory-diag.exe")); }

        public static bool Diag(Store s) { return s.Get("build", "release") == "diag" && DiagThere(); }

        public static string StreamlineDir(Store s)
        {
            string dir = s.Get("streamline_dir", "");
            return dir.Length > 0 && File.Exists(Path.Combine(dir, "sl.interposer.dll")) ? dir : "";
        }

        // The folder of sl.interposer.dll: the folder given, or below it (an SDK's bin\x64).
        public static string InterposerFolder(string folder, int depth)
        {
            try
            {
                if (File.Exists(Path.Combine(folder, "sl.interposer.dll"))) return folder;
                if (depth == 0) return null;
                foreach (string sub in Directory.GetDirectories(folder))
                {
                    string name = Path.GetFileName(sub).ToLowerInvariant();
                    if (name == "development" || name == "arm64" || name == "x86") continue;   // unsigned or other builds
                    string found = InterposerFolder(sub, depth - 1);
                    if (found != null) return found;
                }
            }
            catch (IOException) { }
            catch (UnauthorizedAccessException) { }
            return null;
        }

        // AMD's FidelityFX DLLs (the player's own copy of the SDK: never shipped here). FSR upscaling loads the upscaler
        // (streamline/fsr_upscale.rs); FSR frame generation the loader and the frame generation (streamline/fsr.rs).
        // Each feature is checked for its own (0.8.3 asked all three of both).
        public static readonly string[] FfxUpscaler = { "amd_fidelityfx_upscaler_dx12.dll" };
        public static readonly string[] FfxFrameGen = { "amd_fidelityfx_loader_dx12.dll", "amd_fidelityfx_framegeneration_dx12.dll" };

        // Why `dir` cannot serve `dlls`, or null: each there and signed by AMD.
        public static string FfxProblem(string dir, string[] dlls)
        {
            if (string.IsNullOrEmpty(dir) || !Directory.Exists(dir)) return "no FidelityFX folder is set";
            foreach (string dll in dlls)
            {
                string path = Path.Combine(dir, dll);
                if (!File.Exists(path)) return dll + " is not in that folder";
                if (!SignedByAmd(path)) return dll + " carries no valid AMD signature";
            }
            return null;
        }

        // A signature check takes a while (WinVerifyTrust) and the rows ask often: each file's answer is kept while its
        // size and time stay the same.
        static readonly Dictionary<string, bool> signed = new Dictionary<string, bool>(StringComparer.OrdinalIgnoreCase);

        static bool SignedByAmd(string path)
        {
            FileInfo f = new FileInfo(path);
            string key = path + "|" + f.Length + "|" + f.LastWriteTimeUtc.Ticks;
            bool ok;
            lock (signed) { if (signed.TryGetValue(key, out ok)) return ok; }
            ok = Trust.SignedBy(path, "Advanced Micro Devices");
            lock (signed) { signed[key] = ok; }
            return ok;
        }

        // Why `dir` serves no FSR feature, or null.
        public static string FfxProblem(string dir)
        {
            string up = FfxProblem(dir, FfxUpscaler);
            return up == null || FfxProblem(dir, FfxFrameGen) == null ? null : up;
        }

        // The folder at or below `folder` (at most `depth` down) holding one of AMD's DLLs.
        public static string FfxFolder(string folder, int depth)
        {
            try
            {
                if (File.Exists(Path.Combine(folder, FfxUpscaler[0])) || File.Exists(Path.Combine(folder, FfxFrameGen[1]))) return folder;
                if (depth == 0) return null;
                foreach (string sub in Directory.GetDirectories(folder))
                {
                    string found = FfxFolder(sub, depth - 1);
                    if (found != null) return found;
                }
            }
            catch (IOException) { }
            catch (UnauthorizedAccessException) { }
            return null;
        }

        // The FidelityFX folder chosen, if it still serves one FSR feature ("": none).
        public static string FidelityFxDir(Store s)
        {
            string dir = s.Get("fidelityfx_dir", "");
            return FfxProblem(dir) == null ? dir : "";
        }

        // Where the layer keeps its caches unless told otherwise (victory-core's default).
        public static readonly string DefaultCacheDir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "victory", "cache");

        // The cache folder chosen in the launcher, if it is still there ("": the default).
        public static string CacheDir(Store s)
        {
            string dir = s.Get("cache_dir", "");
            return dir.Length > 0 && Directory.Exists(dir) ? dir : "";
        }

        // Further switches: (NAME with VICTORY_ in front, value) in their order.
        public static List<KeyValuePair<string, string>> ExtraLines(Store s)
        {
            List<KeyValuePair<string, string>> lines = new List<KeyValuePair<string, string>>();
            foreach (string raw in s.Get("extra", "").Split('\n'))
            {
                string line = raw.Trim();
                int eq = line.IndexOf('=');
                if (eq <= 0 || line.StartsWith("#")) continue;
                string name = line.Substring(0, eq).Trim();
                if (!name.StartsWith("VICTORY_", StringComparison.OrdinalIgnoreCase)) name = "VICTORY_" + name;
                lines.Add(new KeyValuePair<string, string>(name.ToUpperInvariant(), line.Substring(eq + 1).Trim()));
            }
            return lines;
        }

        // The value Further switches give `name` (VICTORY_ in front), or null.
        public static string Extra(Store s, string name)
        {
            string found = null;
            foreach (KeyValuePair<string, string> p in ExtraLines(s)) if (p.Key == name) found = p.Value;
            return found;
        }

        // ---- what can apply now ----

        // Why DLSS cannot run now, or null.
        public static string DlssWhy(Store s, Card card)
        {
            if (card.Gb > 0 && !card.Nvidia) return "Needs an NVIDIA RTX card";
            if (!Profile.Upscaler) return Profile.Why_("upscaler");
            if (StreamlineDir(s).Length == 0) return "Needs the Streamline SDK folder (Folders)";
            return null;
        }

        // Why FSR upscaling cannot run now, or null.
        public static string FsrWhy(Store s)
        {
            if (!Profile.Upscaler) return Profile.Why_("upscaler");
            if (FfxProblem(s.Get("fidelityfx_dir", ""), FfxUpscaler) != null) return "Needs AMD's FidelityFX upscaler DLL (Folders)";
            return null;
        }

        public static bool DlssOn(Store s, Card card) { return s.Get("dlss", "balanced") != "off" && DlssWhy(s, card) == null; }

        // FSR upscaling runs when it is chosen, can run, and DLSS does not (the layer takes one or the other).
        public static bool FsrOn(Store s, Card card) { return s.Get("fsr", "off") != "off" && FsrWhy(s) == null && !DlssOn(s, card); }

        // Why AMD FSR frame generation cannot run now, or null: its DLLs, and an upscaling of ours to feed it.
        public static string FsrFgWhy(Store s, Card card)
        {
            if (!Profile.Upscaler) return Profile.Why_("upscaler");
            if (FfxProblem(s.Get("fidelityfx_dir", ""), FfxFrameGen) != null) return "Needs AMD's FidelityFX frame generation DLLs (Folders)";
            bool fed = (DlssOn(s, card) && s.Get("dlss", "balanced") != "dlaa") || FsrOn(s, card);
            return fed ? null : "Needs DLSS (not DLAA) or FSR upscaling on";
        }

        static bool DlssFrames(string fg) { return fg == "1" || fg == "3" || fg == "4" || fg == "5" || fg == "6"; }

        // Why a whole row cannot apply now, or null. Shown in place of its choices.
        public static string RowWhy(Store s, Card card, string key)
        {
            switch (key)
            {
                case "dlss": return DlssWhy(s, card);
                case "fsr": return FsrWhy(s);
                case "fsr_mode":
                    if (FsrWhy(s) != null) return FsrWhy(s);
                    if (s.Get("fsr", "off") == "off") return "Used when FSR upscaling is on";
                    return DlssOn(s, card) ? "DLSS is on and sets the scene's size" : null;
                case "fg_min": return s.Get("framegen", "0") == "0" || s.Get("framegen", "0") == "lossless" ? "Used when DLSS or FSR frame generation is on" : null;
                case "ambient":
                    if (!Profile.Loaded) return ProfileStatus.Needed;
                    return s.Get("rt", "off") != "off" ? "Not used while ray tracing is on" : null;
                case "water": return Profile.Loaded ? null : ProfileStatus.Needed;
                case "build": return DiagThere() ? null : "Needs victory-diag.exe beside foxhound-Kestrel.exe (not in the release)";
            }
            return null;
        }

        // Why one choice of a row cannot apply now, or null. Shown after its name; the choice is kept and applies once
        // its need is met.
        public static string ValueWhy(Store s, Card card, string key, string value)
        {
            if (key == "resolution" && (value == "1440" || value == "3440")) return Profile.Output ? null : Profile.Why_("output");
            if (key == "fps" && value != "title") return Profile.FrameRate ? null : Profile.Why_("frame rate");
            if (key == "framegen" && DlssFrames(value))
            {
                string why = DlssWhy(s, card);
                if (why == null && s.Get("dlss", "balanced") == "off") why = "Needs DLSS on";
                return why;
            }
            if (key == "framegen" && value == "fsr") return FsrFgWhy(s, card);
            return null;
        }

        // The player's choices that will not apply in the next run, with why: for the Play question and the log.
        public static List<string> NotApplied(Store s, Card card)
        {
            List<string> lost = new List<string>();
            Opt[] options = Options(card);
            Func<string, Opt> opt = delegate(string key) { return Array.Find(options, delegate(Opt o) { return o.Key == key; }); };
            string res = s.Get("resolution", "1440");
            string why = ValueWhy(s, card, "resolution", res);
            if (why != null) lost.Add((res == "1440" ? "1440p output" : "3440x1440 output") + ": " + Lower(why) + " (the game's own 4K output instead)");
            string dlss = s.Get("dlss", "balanced");
            why = DlssWhy(s, card);
            // (A card that has no DLSS at all is not told about it each time.)
            if (dlss != "off" && why != null && !(card.Gb > 0 && !card.Nvidia)) lost.Add("DLSS " + Short(opt("dlss").NameOf(dlss)) + ": " + Lower(why));
            why = FsrWhy(s);
            if (s.Get("fsr", "off") != "off" && why != null && !DlssOn(s, card)) lost.Add("FSR upscaling: " + Lower(why));
            string fg = s.Get("framegen", "0");
            why = ValueWhy(s, card, "framegen", fg);
            if (why != null) lost.Add("Frame generation " + Short(opt("framegen").NameOf(fg)) + ": " + Lower(why));
            string fps = s.Get("fps", "title");
            why = ValueWhy(s, card, "fps", fps);
            if (why != null) lost.Add(Short(opt("fps").NameOf(fps)) + ": " + Lower(why) + " (30 fps instead)");
            if (s.Get("water", "light") == "nopatches" && RowWhy(s, card, "water") != null) lost.Add("Water without dark patches: " + Lower(RowWhy(s, card, "water")));
            if (s.Get("ambient", "0.8") != "0.8" && !Profile.Loaded) lost.Add("Dark areas " + s.Get("ambient", "0.8") + ": " + Lower(ProfileStatus.Needed));
            return lost;
        }

        // A choice's name without its explanation in brackets ("60 fps (up to 60; ...)": "60 fps").
        public static string Short(string name)
        {
            int at = name.IndexOf(" (", StringComparison.Ordinal);
            return at > 0 ? name.Substring(0, at) : name;
        }

        public static string Lower(string text) { return text.Length == 0 ? text : char.ToLowerInvariant(text[0]) + text.Substring(1); }

        // The choices of the rows, for the log's header.
        public static string Chosen(Store s, Card card)
        {
            List<string> parts = new List<string>();
            foreach (Opt o in Options(card)) parts.Add(o.Key + "=" + s.Get(o.Key, o.Otherwise));
            return string.Join(" ", parts.ToArray());
        }

        // Values a launcher.ini holds that no row lists (a 0.8.3.2 "1200", a VRAM limit this card cannot use, another
        // card's frame generation): back to the row's default, so what the row shows is what is passed.
        public static void Normalize(Store s, Card card)
        {
            foreach (Opt o in Options(card))
                if (s.Has(o.Key) && Array.IndexOf(o.Values, s.Get(o.Key, o.Otherwise)) < 0) s.Set(o.Key, o.Otherwise);
        }

        // The environment of the status check: where the profile and its table may be.
        public static Dictionary<string, string> ProfileEnvironment(Store s, string here)
        {
            Dictionary<string, string> env = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            env["VICTORY_LAUNCHER_DIR"] = here;
            foreach (string name in Inherited) { string v = Environment.GetEnvironmentVariable(name); if (!string.IsNullOrEmpty(v)) env[name] = v; }
            foreach (KeyValuePair<string, string> p in ExtraLines(s)) env[p.Key] = p.Value;
            return env;
        }

        public static Dictionary<string, string> Environment_(Store s, Card card, string here)
        {
            Dictionary<string, string> env = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            foreach (string kv in Base) { int eq = kv.IndexOf('='); env[kv.Substring(0, eq)] = kv.Substring(eq + 1); }
            ProfileStatus profile = Profile;
            // The engine looks beside this launcher for the title profile and the BCPack table file too.
            env["VICTORY_LAUNCHER_DIR"] = here;
            foreach (string name in Inherited) { string v = Environment.GetEnvironmentVariable(name); if (!string.IsNullOrEmpty(v)) env[name] = v; }
            // The output and the upscalers only where the title profile has their parts (the engine refuses them
            // otherwise; a choice that does not apply is named in the log's header and asked about at Play).
            string res = s.Get("resolution", "1440");
            if (res == "3440" && profile.Output) env["VICTORY_NATIVE_ULTRAWIDE"] = "1";
            else if (res == "1440" && profile.Output) env["VICTORY_NATIVE_1440P"] = "1";
            // Frame generation held off under 30 fps only when the player asks for it.
            if (s.Get("fg_min", "on") == "30") env["VICTORY_FRAMEGEN_MIN_FPS"] = "30";
            string ffx = FidelityFxDir(s);
            if (ffx.Length > 0) env["VICTORY_FIDELITYFX_DIR"] = ffx;
            if (FsrOn(s, card))
            {
                // AMD's PC upscaler in DLSS's place, at the size "FSR quality" sets (it reads DLSS's mode switch).
                env["VICTORY_FSR_UPSCALE"] = "1";
                if (s.Get("fsr", "off") == "3") env["VICTORY_FSR_VERSION"] = "3";
                env["VICTORY_DLSS_MODE"] = s.Get("fsr_mode", "quality");
            }
            string fg = s.Get("framegen", "0");
            if (DlssOn(s, card))
            {
                env["VICTORY_DLSS"] = "1";
                env["VICTORY_DLSS_MODE"] = s.Get("dlss", "balanced");
                env["VICTORY_STREAMLINE_DIR"] = StreamlineDir(s);
                if (DlssFrames(fg))
                {
                    env["VICTORY_FRAMEGEN"] = "1";
                    // 3x to 6x: Multi Frame Generation, RTX 50 only (the layer asks no more than the card can).
                    if (fg != "1" && card.Rtx50) env["VICTORY_FRAMEGEN_FRAMES"] = fg;
                }
            }
            double limit;
            if (double.TryParse(s.Get("vram", "auto"), NumberStyles.Float, CultureInfo.InvariantCulture, out limit) && VramOffered(card, limit))
                env["VICTORY_VRAM_BUDGET_MB"] = ((int)(limit * 1024)).ToString();
            // (auto was "on demand under 11 GB" until 2026-11-28: on a 6 GB card it left a first scene's textures and
            // models missing, ~19,600 waiting; off, as the layer's default, they load)
            if (s.Get("textures", "auto") == "ondemand") env["VICTORY_LEVELS_ON_DEMAND"] = "1";
            env["VICTORY_AMBIENT"] = s.Get("ambient", "0.8");
            // Software ray tracing: the program's structure builder and its traces run as translated shaders
            // (the stand-in light turns itself off while the builder runs: ambient.rs on()).
            string rt = s.Get("rt", "off");
            if (rt == "software") env["VICTORY_BVH_BUILDER"] = "1";
            // Hardware ray tracing, only while the choice is shown (a value kept from a build that showed it does
            // nothing otherwise). No budget is set here: the layer sizes the structures' memory to each card itself.
            else if (rt == "hardware" && HwRtShown) env["VICTORY_HW_RT"] = "1";
            else
            {
                // RT off: skip miss-only ray walks and RT resolve (~9 ms saved on busy scenes; override in Further switches).
                env["VICTORY_BVH_MISS"] = "0";
                env["VICTORY_RT_RESOLVE"] = "0";
            }
            env["VICTORY_DISPLAY"] = s.Get("display", "fullscreen");
            if (s.Get("pads", "direct") == "windows") env["VICTORY_HID_PADS"] = "0";
            if (s.Get("stats", "off") == "on") env["VICTORY_PANEL"] = "1";
            if (s.Get("fps_counter", "off") == "on") env["VICTORY_FPS_OVERLAY"] = "1";
            // "Save PC memory": the 16 GB window layout as one set, with the lock-free reads it was meant to go with
            // (0.8.3 set the first two on every PC with 16 GB or less).
            if (s.Get("pc_memory", "normal") == "save")
            {
                env["VICTORY_WINDOW_KB"] = "1024"; env["VICTORY_WINDOW_TAILS"] = "1";
                env["VICTORY_LOOSE_READ"] = "1"; env["VICTORY_STREAM_BOUND"] = "1";
            }
            // Water without its tiled light (the two programs that leave black tiles on NVIDIA; named by the profile).
            if (s.Get("water", "light") == "nopatches" && profile.Loaded) env["VICTORY_WATER_LEAVE_OUT"] = "1";
            // AMD FSR frame generation (the layer checks AMD's signatures; without the files it stays off and says so).
            if (fg == "fsr" && FsrFgWhy(s, card) == null)
            {
                env["VICTORY_FSR_FRAMEGEN"] = "1";
                // Generation kept inside the picture, the letterbox bars cleared (VIctory-NVIDIA 12e9a1c9).
                env["VICTORY_FG_RECT"] = "auto";
                env["VICTORY_FG_BARS_CLEAR"] = "1";
            }
            if (fg == "lossless")
            {
                // As in the one Lossless Scaling session that did not freeze the development PC (2026-11-30): a window
                // (the app scales it), our helper threads at normal priority, frames at the next refresh, and 2.5 GB of
                // the card left to the app when the card's memory is set to automatic.
                env["VICTORY_DISPLAY"] = "windowed";
                env["VICTORY_TEARING"] = "0";
                env["VICTORY_HELPER_PRIORITY"] = "0";
                if (!env.ContainsKey("VICTORY_VRAM_BUDGET_MB") && card.Gb > 4) env["VICTORY_VRAM_BUDGET_MB"] = ((int)((card.Gb - 2.5) * 1024)).ToString();
            }
            env["VICTORY_LAUNCHER_KEYS"] = "1";
            if (!File.Exists(ControlSet.FilePath)) new ControlSet().Save();
            env["VICTORY_CONTROLS_FILE"] = ControlSet.FilePath;
            if (CacheDir(s).Length > 0) env["VICTORY_CACHE_DIR"] = CacheDir(s);
            // Above 30 only with the profile's frame-rate part, which tells the game the rate (our clock alone would
            // pace a game still running at 30).
            string fps = profile.FrameRate ? s.Get("fps", "title") : "title";
            if (fps == "40") env["VICTORY_FRAME_INTERVAL_MS"] = "25";
            else if (fps == "60") env["VICTORY_FRAME_INTERVAL_MS"] = "16.667";
            // No limit: our clock does not wait, and with the profile's frame_rate group the program gets rate 0, its own
            // "no limit" (victory_loader::frame_rate::title_rate).
            else if (fps == "none") env["VICTORY_FRAME_INTERVAL_MS"] = "0";
            // Players 2-4: saves and settings in a data folder of their own (issue #11).
            string player = s.Get("profile", "1");
            if (player == "2" || player == "3" || player == "4")
            {
                env["VICTORY_DATA_DIR"] = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "victory", "data-profile" + player);
                env["VICTORY_GAMERTAG"] = "Player " + player;
            }
            env["VICTORY_LOG"] = s.Get("log", "full") == "warn" ? "warn" : "info";
            if (Diag(s)) env["VICTORY_RECORD"] = CaptureDir;
            foreach (KeyValuePair<string, string> p in ExtraLines(s)) env[p.Key] = p.Value;
            return env;
        }

        // The title's executable in a folder (or one folder below it); null: none or several.
        public static string FindExecutable(string folder)
        {
            try
            {
                string found = OneExecutable(folder);
                if (found != null) return found;
                foreach (string sub in Directory.GetDirectories(folder))
                {
                    found = OneExecutable(sub);
                    if (found != null) return found;
                }
            }
            catch (IOException) { }
            catch (UnauthorizedAccessException) { }
            return null;
        }

        static string OneExecutable(string folder)
        {
            string[] exes;
            try { exes = Directory.GetFiles(folder, "*.exe"); }
            catch (IOException) { return null; }
            catch (UnauthorizedAccessException) { return null; }
            if (exes.Length == 1) return exes[0];
            string game = null;
            int games = 0;
            foreach (string e in exes)
                if (Path.GetFileName(e).StartsWith("game", StringComparison.OrdinalIgnoreCase)) { game = e; games++; }
            return games == 1 ? game : null;
        }
    }

    // "Recommended for this PC": looks at the graphics card (model, memory), the monitor (pixels, refresh rate), the RAM,
    // the processor's threads, Windows' GPU scheduling and the title profile, and picks the rows' values for the highest
    // frame rate that keeps the picture. Measured on one PC only (a 12 GB RTX card, 1440p, 32 GB, 16 threads): what is
    // chosen for other hardware follows the rules below, not tests, and the window says so. It never picks a choice that
    // cannot apply now (one the profile, a folder or the card does not allow).
    static class Recommended
    {
        // 6 GB and under: DLSS Ultra Performance once the small-card profile shows the scene's size limits such cards.
        static readonly bool SmallUltra = false;

        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        struct DevMode
        {
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string DeviceName;
            public short SpecVersion, DriverVersion, Size, DriverExtra;
            public int Fields, PositionX, PositionY, DisplayOrientation, DisplayFixedOutput;
            public short Color, Duplex, YResolution, TTOption, Collate;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string FormName;
            public short LogPixels;
            public int BitsPerPel, PelsWidth, PelsHeight, DisplayFlags, DisplayFrequency;
            public int ICMMethod, ICMIntent, MediaType, DitherType, Reserved1, Reserved2, PanningWidth, PanningHeight;
        }

        [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern bool EnumDisplaySettingsW(string device, int mode, ref DevMode dm);

        // The primary monitor's mode in real pixels (whatever Windows' scaling is) and its refresh rate; zeros: not known.
        public static void Monitor(out int width, out int height, out int hz)
        {
            width = height = hz = 0;
            try
            {
                DevMode dm = new DevMode();
                dm.Size = (short)Marshal.SizeOf(typeof(DevMode));
                if (EnumDisplaySettingsW(null, -1, ref dm)) { width = dm.PelsWidth; height = dm.PelsHeight; hz = dm.DisplayFrequency; }
            }
            catch (Exception) { }
        }

        // 20, 30, 40, 50 for a GeForce RTX card of that series; 0: another card.
        public static int RtxSeries(Card card)
        {
            if (!card.Nvidia) return 0;
            System.Text.RegularExpressions.Match m = System.Text.RegularExpressions.Regex.Match(card.Name, @"RTX\s*(\d\d)\d\d");
            return m.Success ? int.Parse(m.Groups[1].Value) : 0;
        }

        // Under this much card memory: the Series S profile, at the first start and in Recommended alike
        // (0.8.3 sent 10-11 GB cards to Series S at the first start and to Series X here). The Series X profile takes
        // about 11.6 GB at 1440p; a 12 GB card reports a little less than 12.
        public const double SeriesXGb = 11.5;

        // What was found, the values to set (row key, value) in the rows' order, and what the player should know.
        public static List<KeyValuePair<string, string>> For(Store store, Card card, out string found, List<string> notes)
        {
            int width, height, hz;
            Monitor(out width, out height, out hz);
            double ram = MemoryCheck.RamGb();
            int threads = Environment.ProcessorCount;
            ProfileStatus profile = Settings.Profile;
            found = string.Format("Graphics card: {0}\nMonitor: {1}\nRAM: {2}\nProcessor: {3} threads\nTitle profile: {4}",
                card.Gb > 0 ? string.Format("{0}, {1:0.#} GB", card.Name, card.Gb) : "not found",
                width > 0 ? string.Format("{0} x {1}{2}", width, height, hz > 1 ? ", " + hz + " Hz" : "") : "not found",
                // (Windows reports a little less than is installed: 31.2 of 32 GB.)
                ram > 0 ? string.Format("{0:0} GB", Math.Ceiling(ram)) : "not found",
                threads,
                profile.Loaded ? (profile.ExeDiffers ? "loaded, for another copy of the .exe" : "loaded") : "not loaded");
            List<KeyValuePair<string, string>> picks = new List<KeyValuePair<string, string>>();
            // The console profile and the output: by the card's memory, then by the PC's, then by the monitor.
            string res = store.Get("resolution", "1440");
            if (card.Gb <= 0) notes.Add("No graphics card was found: the resolution is left as it is.");
            else if (card.Gb < SeriesXGb)
            {
                res = "1080";
                notes.Add(string.Format("{0:0} GB of card memory: the Series S profile (1080p inside), the lightest on memory (the Series X profile takes about 11.6 GB). Close other programs that use the graphics card.", card.Gb));
            }
            // The PC's memory decides too: on the tested PC (32 GB, 2026-12-01) the game held 27 to 28 GB with the
            // Series X profile within two minutes, which a PC of the 16 GB class can only page (foxhound#285, #297).
            // Under 20 GB (Windows reports a little less than is installed, and 24 GB PCs are left alone): Series S,
            // whatever the card. Series S is lighter, not light: measured the same day it held 22 to 25 GB within
            // two minutes (card budgets of 6, 8 and 12 GB) and 27.5 GB after five minutes of play, so a 16 GB PC
            // pages with either profile; the note says so, and that this is a rule, not a measurement on such a PC.
            else if (ram > 0 && ram < 20)
            {
                res = "1080";
                notes.Add(string.Format("{0:0} GB of RAM: the Series S profile (1080p inside), the lighter of the two on the PC's memory. It still holds 22 to 25 GB (the Series X profile about 28 GB), so expect paging and stutter; close other programs and keep the page file on a fast drive. (A rule: no 16 GB PC was measured with both.)", Math.Ceiling(ram)));
            }
            else if (card.Gb >= 15.5 && height >= 2160)
            {
                res = "4k";
                notes.Add("4K monitor and 16 GB or more of card memory: 4K output. Not tested on the development PC, which has a 1440p monitor.");
            }
            else if (profile.Output)
            {
                res = "1440";
                if (height > 0 && height < 1440) notes.Add(string.Format("The monitor is {0} x {1}: the 1440p picture is scaled to it.", width, height));
                else if (height >= 2160) notes.Add("4K monitor, but under 16 GB of card memory: 1440p, scaled to the monitor.");
            }
            else
            {
                // Without the profile's output part there is no 1440p: the Series X profile's own output is 4K.
                res = "4k";
                notes.Add("Without the title profile the Series X profile runs at the game's own 4K output, with no upscaling, which is heavier than 1440p. Load the title profile for the tested 1440p output and DLSS, then press this again.");
            }
            picks.Add(new KeyValuePair<string, string>("resolution", res));
            // The scene's size, for DLSS and FSR alike. Under 12 GB: Performance (memory); 12 to 19 GB: Balanced (4K:
            // Performance); 20 GB and more: Quality (4K: Balanced). (6 GB and under, `small`: Ultra Performance once the
            // small-card profile shows the scene's size is what limits such cards; until then Performance.)
            bool small = card.Gb > 0 && card.Gb < 7;
            string mode = small && SmallUltra ? "ultraperformance"
                : card.Gb > 0 && card.Gb < SeriesXGb ? "performance"
                : card.Gb >= 19.5 ? (res == "4k" ? "balanced" : "quality")
                : res == "4k" ? "performance" : "balanced";
            int series = RtxSeries(card);
            string dlssWhy = Settings.DlssWhy(store, card), fsrWhy = Settings.FsrWhy(store);
            if (dlssWhy == null)
            {
                picks.Add(new KeyValuePair<string, string>("dlss", mode));
                picks.Add(new KeyValuePair<string, string>("fsr", "off"));
                // Frame generation: left off. Until v0.8.2 it held the title at 14 fps on the tested PC (the present
                // call blocked about 67 ms a frame; foxhound#153); since v0.8.3 it shows 60 frames for 30 rendered
                // there (2026-12-01, 12 GB card). The owner's rule (2026-12-02): frame generation only where a steady 30
                // frames are rendered without it; generated frames over fewer feel worse than they look.
                if (series >= 40 && card.Gb > 0 && card.Gb < SeriesXGb)
                    notes.Add("Frame generation stays off: it is meant for a game that already renders a steady 30 fps, which cards with under 12 GB of memory were not shown to hold. Leave it off unless the frame-rate counter shows 30 in busy scenes.");
                else if (series >= 40)
                    notes.Add("Frame generation is left off. Turn it on only if the game already renders a steady 30 fps without it (the frame-rate counter shows the rendered rate); it then shows 60 (tested on a 12 GB card: 30 rendered, 60 shown) and needs some card memory of its own.");
            }
            else if (fsrWhy == null && (!card.Nvidia || series == 0))
            {
                // AMD, Intel and older NVIDIA cards: FSR upscaling at the same sizes (0.8.3 never set it).
                picks.Add(new KeyValuePair<string, string>("fsr", "auto"));
                picks.Add(new KeyValuePair<string, string>("fsr_mode", mode));
                notes.Add("No DLSS on this card: FSR upscaling (FSR 4 where AMD's driver offers it, else 3.1). Not measured on the development PC.");
            }
            else
            {
                picks.Add(new KeyValuePair<string, string>("fsr", "off"));
                if (card.Nvidia && series >= 20 && !profile.Upscaler)
                    notes.Add("DLSS needs the title profile: load it, then press this again.");
                else if (card.Nvidia && series >= 20 && Settings.StreamlineDir(store).Length == 0)
                    notes.Add("DLSS is not set up: choose the Streamline SDK folder (All settings, Folders), then press this again.");
                else if (!card.Nvidia && card.Gb > 0)
                    notes.Add("No DLSS on this card. FSR upscaling needs the title profile and AMD's FidelityFX upscaler DLL (All settings, Folders); with both, press this again.");
            }
            picks.Add(new KeyValuePair<string, string>("framegen", "0"));
            // 60: the title's limit lifted. On the tested PC (2026-11-30, 300 s from the bench save) gameplay went from
            // 30.0 to 38.8 fps median (never under 33.5 there), busy scenes from 30.0 to 31.7, the picture the same.
            // v0.8.2 (user's choice, 2026-11-30): a steady 30 is recommended for everyone; 60 raises light scenes
            // only and makes the rate swing between them and busy ones.
            picks.Add(new KeyValuePair<string, string>("fps", "title"));
            if (ram >= 30 && threads >= 12) notes.Add("Frame rate 30, steady. 60 can be chosen by hand (it needs the title profile): more frames in light scenes (about 39 fps tested), busy scenes stay near 20-30, so the rate swings.");
            else notes.Add("Frame rate 30, steady (60 also needs 30 GB of RAM and 12 processor threads or more).");
            picks.Add(new KeyValuePair<string, string>("vram", "auto"));
            picks.Add(new KeyValuePair<string, string>("textures", "auto"));
            picks.Add(new KeyValuePair<string, string>("ambient", "0.8"));
            // v0.8.2 fixed the water's dark blocks: its lighting is on again for everyone.
            picks.Add(new KeyValuePair<string, string>("water", "light"));
            picks.Add(new KeyValuePair<string, string>("rt", "off"));
            if (!profile.Loaded) notes.Add("No title profile: textures packed with BCPack show flat grey, lit rooms and places flood with white glare (the light estimate needs the profile) and some known shader faults are not fixed. Load it for the tested picture.");
            if (ram > 0 && ram < 30) notes.Add(string.Format("{0:0} GB of RAM: the tested PC has 32 GB, and the game uses about 48 GB of memory in all. The page file must cover the rest (Play warns when it cannot).", ram));
            if (threads < 12) notes.Add(string.Format("{0} processor threads (tested: 16): the processor is the limit in busy scenes, expect under 30 fps there.", threads));
            return picks;
        }

        // Shows what was found and what would change, and sets it if the player agrees. Whether anything was set.
        // `quiet`: nothing is shown when the settings are the recommended ones already. `lead`: a sentence before it all.
        public static bool Ask(IWin32Window owner, Store store, Card card, bool quiet, string lead)
        {
            string found;
            List<string> notes = new List<string>();
            List<KeyValuePair<string, string>> picks = For(store, card, out found, notes);
            Opt[] options = Settings.Options(card);
            StringBuilder text = new StringBuilder();
            if (!string.IsNullOrEmpty(lead)) text.Append(lead).Append("\n\n");
            text.Append("Found on this PC\n").Append(found).Append("\n\nRecommended\n");
            int changes = 0;
            foreach (KeyValuePair<string, string> pick in picks)
            {
                Opt o = Array.Find(options, delegate(Opt x) { return x.Key == pick.Key; });
                if (o == null) continue;
                int to = Array.IndexOf(o.Values, pick.Value), from = Array.IndexOf(o.Values, store.Get(o.Key, o.Otherwise));
                if (to < 0) continue;
                text.Append(o.Label).Append(": ").Append(o.Names[to]);
                if (from != to) { changes++; text.Append("   (now: ").Append(from < 0 ? "?" : o.Names[from]).Append(")"); }
                text.Append("\n");
            }
            if (notes.Count > 0)
            {
                text.Append("\nNotes\n");
                foreach (string note in notes) text.Append("- ").Append(note).Append("\n");
            }
            text.Append("\nMeasured on one PC (a 12 GB RTX card, 1440p). For other hardware these are rules, not test results.");
            if (changes == 0)
            {
                if (quiet) return false;
                MessageBox.Show(owner, text + "\n\nThe settings are these already.", "Recommended settings", MessageBoxButtons.OK, MessageBoxIcon.Information);
                return false;
            }
            if (MessageBox.Show(owner, text + string.Format("\n\nSet {0}?", changes == 1 ? "this 1 setting" : "these " + changes + " settings"),
                    "Recommended settings", MessageBoxButtons.YesNo, MessageBoxIcon.Question) != DialogResult.Yes)
                return false;
            foreach (KeyValuePair<string, string> pick in picks) store.Set(pick.Key, pick.Value);
            store.Save();
            return true;
        }
    }

    // The main window's presets: Recommended, and three variations of it that change only the scene's size (DLSS or FSR
    // quality) and, for performance, the water's light. The preset shown is the one the rows match; any other set of
    // values is "Custom".
    static class Presets
    {
        public static readonly string[] Keys = { "recommended", "performance", "balanced", "quality" };
        public static readonly string[] Names = { "Recommended for this PC", "Best performance", "Balanced", "Best quality" };
        public static readonly string[] Texts = {
            "The settings for this PC's card, memory and monitor (measured on a 12 GB RTX card; rules for others).",
            "As Recommended, with the smallest tested scene for DLSS or FSR and the water's light left out where the title profile allows.",
            "As Recommended, with DLSS or FSR at Balanced.",
            "As Recommended, with DLSS or FSR at Quality (Balanced on cards under 10 GB).",
        };

        public static List<KeyValuePair<string, string>> Picks(string preset, Store s, Card card)
        {
            string found;
            List<KeyValuePair<string, string>> picks = Recommended.For(s, card, out found, new List<string>());
            if (preset == "recommended") return picks;
            bool small = card.Gb > 0 && card.Gb < 10;
            string mode = preset == "performance" ? "performance" : preset == "balanced" || small ? "balanced" : "quality";
            for (int i = 0; i < picks.Count; i++)
            {
                string k = picks[i].Key, v = picks[i].Value;
                // (DLSS that Recommended leaves off, or at DLAA, stays so: a preset changes only the scene's size.)
                if ((k == "dlss" && v != "off" && v != "dlaa") || k == "fsr_mode") picks[i] = new KeyValuePair<string, string>(k, mode);
                else if (k == "water" && preset == "performance" && Settings.Profile.Loaded) picks[i] = new KeyValuePair<string, string>(k, "nopatches");
            }
            return picks;
        }

        // A row's value as the rows show it (its default when none is stored).
        static string Now(Store s, Opt[] options, string key)
        {
            Opt o = Array.Find(options, delegate(Opt x) { return x.Key == key; });
            return s.Get(key, o != null ? o.Otherwise : null);
        }

        // The preset the rows match, or "custom".
        public static string Current(Store s, Card card)
        {
            Opt[] options = Settings.Options(card);
            foreach (string preset in Keys)
            {
                bool all = true;
                foreach (KeyValuePair<string, string> pick in Picks(preset, s, card))
                    if (Now(s, options, pick.Key) != pick.Value) { all = false; break; }
                if (all) return preset;
            }
            return "custom";
        }

        // Sets a preset's values; the rows' names of what changed.
        public static List<string> Apply(string preset, Store s, Card card)
        {
            Opt[] options = Settings.Options(card);
            List<string> changed = new List<string>();
            foreach (KeyValuePair<string, string> pick in Picks(preset, s, card))
            {
                if (Now(s, options, pick.Key) == pick.Value && s.Has(pick.Key)) continue;
                Opt o = Array.Find(options, delegate(Opt x) { return x.Key == pick.Key; });
                if (o != null && Now(s, options, pick.Key) != pick.Value) changed.Add(o.Label + ": " + o.NameOf(pick.Value));
                s.Set(pick.Key, pick.Value);
            }
            s.Save();
            return changed;
        }
    }

    // Display scaling (issue #38). The forms are laid out by hand in pixels of a 96-DPI screen, while their
    // fonts, given in points, grow with the display's scaling; at 150 % the text no longer fitted its places.
    // Each form's finished layout is scaled once by the display's DPI before it is shown (WinForms' own
    // automatic scaling is off, so nothing is scaled twice). FOXHOUND_TEST_DPI=<dpi> lays the windows out as
    // at that DPI on any screen (fonts made bigger to match), to check them without changing Windows.
    static class Scaling
    {
        static readonly float screen = ScreenDpi();
        public static readonly float Dpi = TestDpi() > 0 ? TestDpi() : screen;

        static float ScreenDpi()
        {
            try { using (Graphics g = Graphics.FromHwnd(IntPtr.Zero)) return g.DpiX > 0 ? g.DpiX : 96f; }
            catch (Exception) { return 96f; }
        }

        static float TestDpi()
        {
            float v;
            string t = Environment.GetEnvironmentVariable("FOXHOUND_TEST_DPI");
            return t != null && float.TryParse(t, NumberStyles.Float, CultureInfo.InvariantCulture, out v) && v >= 72f && v <= 480f ? v : 0f;
        }

        // A font of `points` as it looks at Dpi (the screen's own unless testing).
        public static Font Font(string name, float points)
        {
            return new Font(name, points * Dpi / screen);
        }

        public static void Fit(Form f)
        {
            float k = Dpi / 96f;
            Point at = f.Location;
            Size before = f.ClientSize;
            if (Math.Abs(k - 1f) >= 0.01f)
            {
                f.Scale(new SizeF(k, k));
                f.Location = at;
            }
            // A window taller or wider than the screen's working area (a small screen, or large scaling) is
            // cut to it, and what does not fit is reached by scrolling, so the Play row can always be reached.
            Size full = new Size((int)Math.Round(before.Width * k), (int)Math.Round(before.Height * k));
            Rectangle work = Screen.FromPoint(at).WorkingArea;
            int chromeW = f.Width - f.ClientSize.Width, chromeH = f.Height - f.ClientSize.Height;
            bool tall = full.Height + chromeH > work.Height;
            bool wide = full.Width + chromeW > work.Width;
            if (tall || wide)
            {
                // Room for the vertical scroll bar, so a window that only lacks height scrolls up and down only.
                int bar = tall ? SystemInformation.VerticalScrollBarWidth : 0;
                f.Size = new Size(Math.Min(full.Width + chromeW + bar, work.Width), Math.Min(full.Height + chromeH, work.Height));
                f.AutoScroll = true;
                f.AutoScrollMinSize = full;
                f.Location = new Point(Math.Max(work.Left, Math.Min(f.Left, work.Right - f.Width)),
                                       Math.Max(work.Top, Math.Min(f.Top, work.Bottom - f.Height)));
            }
        }
    }

    class ScaledForm : Form
    {
        bool fitted;

        protected override void OnLoad(EventArgs e)
        {
            if (!fitted) { fitted = true; Scaling.Fit(this); }
            base.OnLoad(e);
        }
    }

    static class Theme
    {
        public static readonly Color Back = Color.FromArgb(24, 26, 31);
        public static readonly Color Panel = Color.FromArgb(34, 37, 44);
        public static readonly Color Text = Color.FromArgb(232, 234, 238);
        public static readonly Color Dim = Color.FromArgb(160, 166, 178);
        public static readonly Color Accent = Color.FromArgb(232, 142, 48);
        public static readonly Color Good = Color.FromArgb(120, 200, 130);
        public static readonly Color Line = Color.FromArgb(58, 62, 72);
        public static readonly Font Body = Scaling.Font("Segoe UI", 9.5f);
        public static readonly Font Small = Scaling.Font("Segoe UI", 8.5f);
        public static readonly Font Strong = Scaling.Font("Segoe UI Semibold", 10f);
        public static readonly Font SectionFont = Scaling.Font("Segoe UI Semibold", 11f);
        public static readonly Font Head = Scaling.Font("Segoe UI Semibold", 17f);
        public static readonly Font PlayFont = Scaling.Font("Segoe UI Semibold", 14f);

        // A group's heading at (x, y) with a thin line under it across `w`; 36 units tall with its gap. The heading is
        // returned (the main window colours its next step).
        public static Label Section(Control parent, string text, int x, int y, int w)
        {
            Label l = Label(text, SectionFont, Text);
            l.Location = new Point(x, y);
            Panel rule = new Panel();
            rule.BackColor = Line;
            rule.Location = new Point(x, y + 26); rule.Size = new Size(w, 1);
            parent.Controls.Add(l);
            parent.Controls.Add(rule);
            return l;
        }

        public static Button Button(string text, bool accent)
        {
            Button b = new Button();
            b.Text = text;
            b.FlatStyle = FlatStyle.Flat;
            b.FlatAppearance.BorderColor = accent ? Accent : Color.FromArgb(70, 75, 88);
            b.BackColor = accent ? Accent : Panel;
            b.ForeColor = accent ? Color.Black : Text;
            b.Font = accent ? Scaling.Font("Segoe UI Semibold", 10.5f) : Body;
            b.Height = 34;
            return b;
        }

        public static Label Label(string text, Font font, Color color)
        {
            Label l = new Label();
            l.Text = text; l.Font = font; l.ForeColor = color; l.BackColor = Color.Transparent; l.AutoSize = true;
            return l;
        }
    }

    // A folder asked for by its path (typed or pasted) or through the folder picker (Browse): foxhound#94, #162.
    class FolderForm : ScaledForm
    {
        readonly TextBox box = new TextBox();

        string Chosen { get { return box.Text.Trim().Trim('"').Trim(); } }

        FolderForm(string description, string start, bool newFolder)
        {
            Text = "foxhound-Kestrel";
            FormBorderStyle = FormBorderStyle.FixedDialog;
            MaximizeBox = false; MinimizeBox = false; ShowInTaskbar = false;
            StartPosition = FormStartPosition.CenterParent;
            BackColor = Theme.Back;
            AutoScaleMode = AutoScaleMode.None;
            ClientSize = new Size(640, 210);
            Label what = Theme.Label(description, Theme.Body, Theme.Text);
            what.AutoSize = false; what.Location = new Point(20, 14); what.Size = new Size(600, 84);
            Label how = Theme.Label("Type or paste the folder's path, or choose it with Browse.", Theme.Small, Theme.Dim);
            how.Location = new Point(20, 102);
            box.Font = Theme.Body; box.Location = new Point(20, 124); box.Width = 490;
            box.BackColor = Theme.Panel; box.ForeColor = Theme.Text; box.BorderStyle = BorderStyle.FixedSingle;
            box.Text = start ?? "";
            Button browse = Theme.Button("Browse...", false);
            browse.Location = new Point(520, 120); browse.Width = 100;
            browse.Click += delegate
            {
                using (FolderBrowserDialog d = new FolderBrowserDialog())
                {
                    d.Description = description;
                    d.ShowNewFolderButton = newFolder;
                    if (Directory.Exists(Chosen)) d.SelectedPath = Chosen;
                    if (d.ShowDialog(this) == DialogResult.OK) box.Text = d.SelectedPath;
                }
            };
            Button ok = Theme.Button("OK", true);
            ok.Location = new Point(410, 162); ok.Width = 100; ok.DialogResult = DialogResult.OK;
            Button cancel = Theme.Button("Cancel", false);
            cancel.Location = new Point(520, 162); cancel.Width = 100; cancel.DialogResult = DialogResult.Cancel;
            AcceptButton = ok; CancelButton = cancel;
            Controls.AddRange(new Control[] { what, how, box, browse, ok, cancel });
        }

        // The folder given, null when the dialog was left or nothing was entered.
        public static string Ask(IWin32Window owner, string description, string start, bool newFolder)
        {
            using (FolderForm f = new FolderForm(description, start, newFolder))
                return f.ShowDialog(owner) == DialogResult.OK && f.Chosen.Length > 0 ? f.Chosen : null;
        }
    }

    // The rows of options in their groups: a label and a list each, and in the F1 menu when a change takes effect.
    // A row that cannot apply now is greyed with the reason in place of its choices; a choice that cannot apply says
    // why after its name (it is kept, and applies once its need is met). The text under the rows (or in `hint`)
    // explains the row last clicked.
    class OptionsPanel : Panel
    {
        readonly Store store;
        readonly Card card;
        readonly Opt[] options;
        readonly Dictionary<string, ComboBox> boxes = new Dictionary<string, ComboBox>();
        readonly Dictionary<string, string> atStart = new Dictionary<string, string>();
        bool filling;
        public readonly Label Hint;
        public event Action<Opt> Changed;
        // (196: "Frame generation under 30 fps" fits; the F1 menu had 130.)
        const int LabelWidth = 196, Row = 32;

        public OptionsPanel(Store store, Card card, bool menu, int width, Label hint)
        {
            this.store = store; this.card = card;
            options = Settings.Options(card);
            BackColor = Theme.Back;
            Width = width;
            int y = 0, tagWidth = menu ? 96 : 0;
            string group = null;
            foreach (Opt o in options)
            {
                if (o.Group != group)
                {
                    if (group != null) y += 10;
                    group = o.Group;
                    Theme.Section(this, o.Group, 0, y, width);
                    y += 36;
                }
                Label l = Theme.Label(o.Label, Theme.Body, Theme.Text);
                l.Location = new Point(0, y + 5);
                Controls.Add(l);
                ComboBox c = new ComboBox();
                c.DropDownStyle = ComboBoxStyle.DropDownList;
                c.FlatStyle = FlatStyle.Flat;
                c.BackColor = Theme.Panel; c.ForeColor = Theme.Text; c.Font = Theme.Body;
                c.Location = new Point(LabelWidth, y);
                c.Width = width - LabelWidth - tagWidth - (menu ? 10 : 0);
                c.Tag = o;
                c.SelectedIndexChanged += OnPick;
                c.Enter += delegate(object sender, EventArgs e) { ShowHint((Opt)((ComboBox)sender).Tag); };
                // (A greyed list takes no clicks: its label explains it.)
                l.Cursor = Cursors.Hand;
                l.Click += delegate { ShowHint(o); };
                Controls.Add(c);
                boxes[o.Key] = c;
                if (menu)
                {
                    Label tag = Theme.Label(o.Live ? "at once" : "after restart", Theme.Small, o.Live ? Theme.Good : Theme.Accent);
                    tag.Location = new Point(width - tagWidth, y + 6);
                    Controls.Add(tag);
                }
                y += Row;
            }
            if (hint != null)
            {
                Hint = hint;
                Height = y;
            }
            else
            {
                Hint = new Label();
                Hint.Font = Theme.Small; Hint.ForeColor = Theme.Dim; Hint.BackColor = Theme.Back;
                Hint.Location = new Point(0, y + 4);
                Hint.Size = new Size(width, 64);
                Controls.Add(Hint);
                Height = y + 72;
            }
            Fill();
            foreach (Opt o in options) atStart[o.Key] = store.Get(o.Key, o.Otherwise);
        }

        // Selections from the store; rows and choices that cannot apply say why.
        public void Fill()
        {
            filling = true;
            foreach (Opt o in options)
            {
                ComboBox c = boxes[o.Key];
                string why = Settings.RowWhy(store, card, o.Key);
                c.BeginUpdate();
                c.Items.Clear();
                int widest = 0;
                if (why != null)
                {
                    c.Items.Add(why);
                    c.SelectedIndex = 0;
                    c.Enabled = false;
                }
                else
                {
                    foreach (string v in o.Values)
                    {
                        string vWhy = Settings.ValueWhy(store, card, o.Key, v);
                        string name = o.NameOf(v) + (vWhy == null ? "" : " (" + Settings.Lower(vWhy) + ")");
                        c.Items.Add(name);
                        widest = Math.Max(widest, TextRenderer.MeasureText(name, c.Font).Width);
                    }
                    int at = Array.IndexOf(o.Values, store.Get(o.Key, o.Otherwise));
                    c.SelectedIndex = at < 0 ? Math.Max(0, Array.IndexOf(o.Values, o.Otherwise)) : at;
                    c.Enabled = true;
                }
                // The open list as wide as its longest choice (the closed box can cut a long one).
                c.DropDownWidth = Math.Max(c.Width, widest + SystemInformation.VerticalScrollBarWidth + 8);
                c.EndUpdate();
            }
            filling = false;
        }

        // The options changed since this panel was made that need a restart.
        public int WaitingForRestart()
        {
            int n = 0;
            foreach (Opt o in options)
                if (!o.Live && atStart[o.Key] != store.Get(o.Key, o.Otherwise)) n++;
            return n;
        }

        void ShowHint(Opt o)
        {
            string why = Settings.RowWhy(store, card, o.Key);
            string valueWhy = why == null ? Settings.ValueWhy(store, card, o.Key, store.Get(o.Key, o.Otherwise)) : null;
            string lead = why != null ? why + ". " : valueWhy != null ? "Your choice does not apply now: " + Settings.Lower(valueWhy) + ". " : "";
            Hint.Text = o.Label + ": " + lead + o.Hint;
        }

        void OnPick(object sender, EventArgs e)
        {
            if (filling) return;
            ComboBox c = (ComboBox)sender;
            Opt o = (Opt)c.Tag;
            if (c.SelectedIndex < 0 || c.SelectedIndex >= o.Values.Length) return;
            string value = o.Values[c.SelectedIndex];
            // Software ray tracing puts up to 4 GB more on the card: asked on a card under 12 GB.
            if (o.Key == "rt" && value == "software" && card.Gb > 0 && card.Gb < 12
                && MessageBox.Show(c.FindForm(),
                    string.Format("Software ray tracing places up to 4 GB more on the card. This card has {0:0.#} GB: the game's memory can overflow into the PC's memory, which is slower, and frame rates can fall far.\n\nTurn it on anyway?", card.Gb),
                    "foxhound-Kestrel", MessageBoxButtons.YesNo, MessageBoxIcon.Warning, MessageBoxDefaultButton.Button2) != DialogResult.Yes)
            {
                Fill();
                return;
            }
            store.Set(o.Key, value);
            // Frame generation of AMD's or Lossless Scaling's with DLSS Quality froze the development PC; with Balanced not.
            // The player's DLSS choice is theirs: asked, never changed silently (owner, 2026-12-02).
            string fgNow = store.Get("framegen", "0"), dlssNow = store.Get("dlss", "balanced");
            if (o.Key == "framegen" && (fgNow == "fsr" || fgNow == "lossless") && (dlssNow == "quality" || dlssNow == "dlaa") && Settings.DlssOn(store, card)
                && MessageBox.Show(c.FindForm(),
                    "AMD FSR 3 or Lossless Scaling frame generation together with DLSS " + (dlssNow == "dlaa" ? "DLAA" : "Quality") +
                    " froze the development PC; with DLSS Balanced it did not.\n\nSet DLSS to Balanced? (No keeps your choice.)",
                    "foxhound-Kestrel", MessageBoxButtons.YesNo, MessageBoxIcon.Question, MessageBoxDefaultButton.Button1) == DialogResult.Yes)
                store.Set("dlss", "balanced");
            // AMD FSR frame generation takes its inputs from an upscaling of ours: DLSS's or FSR's. Asked, never set
            // silently (owner, 2026-12-02), and only when FSR upscaling can run; No keeps the choice, and the row then
            // says why it does not apply.
            bool upscalerOn = (Settings.DlssOn(store, card) && store.Get("dlss", "balanced") != "dlaa") || Settings.FsrOn(store, card);
            if ((o.Key == "framegen" || o.Key == "fsr" || o.Key == "dlss") && store.Get("framegen", "0") == "fsr" && !upscalerOn && Settings.FsrWhy(store) == null
                && MessageBox.Show(c.FindForm(),
                    "AMD FSR frame generation needs DLSS or FSR upscaling: without one the game can stop on its own check, and frame generation stays off.\n\nTurn FSR upscaling on" + (store.Get("dlss", "balanced") == "dlaa" ? " in place of DLSS DLAA (DLAA upscales nothing)" : "") + "? (No keeps your choice.)",
                    "foxhound-Kestrel", MessageBoxButtons.YesNo, MessageBoxIcon.Question, MessageBoxDefaultButton.Button1) == DialogResult.Yes)
            {
                store.Set("fsr", "auto");
                // (FSR upscaling runs only with DLSS off: the layer takes one or the other.)
                if (store.Get("dlss", "balanced") == "dlaa") store.Set("dlss", "off");
            }
            store.Save();
            Fill();
            ShowHint(o);
            if (Changed != null) Changed(o);
        }
    }

    class LoadingForm : ScaledForm
    {
        readonly Label stage, detail;
        readonly ProgressBar bar;
        readonly Button skip;
        public event Action Cancelled, Skipped;

        public LoadingForm()
        {
            Text = "foxhound-Kestrel";
            FormBorderStyle = FormBorderStyle.FixedDialog;
            MaximizeBox = false; MinimizeBox = false; ControlBox = false;
            StartPosition = FormStartPosition.CenterScreen;
            BackColor = Theme.Back;
            AutoScaleMode = AutoScaleMode.None;
            ClientSize = new Size(560, 236);
            Label head = Theme.Label("Getting ready", Theme.Head, Theme.Text);
            head.Location = new Point(24, 18);
            stage = Theme.Label("", Theme.Body, Theme.Text);
            stage.Location = new Point(26, 66);
            bar = new ProgressBar();
            bar.Location = new Point(26, 94); bar.Size = new Size(508, 14);
            bar.Style = ProgressBarStyle.Marquee; bar.MarqueeAnimationSpeed = 25;
            detail = new Label();
            detail.Font = Theme.Small; detail.ForeColor = Theme.Dim;
            detail.Location = new Point(26, 114); detail.Size = new Size(508, 66);
            Button cancel = Theme.Button("Cancel", false);
            cancel.Location = new Point(444, 186); cancel.Width = 90;
            // Asked first, with No as the default: a stray click or key on this window ended a preparation
            // twice in one evening (2026-12-01), and what was compiled so far would have been kept either way.
            cancel.Click += delegate
            {
                if (MessageBox.Show(this, "Stop getting ready and go back to the launcher?\n\nWhat is done so far is kept; the rest is done at the next start.",
                        "foxhound-Kestrel", MessageBoxButtons.YesNo, MessageBoxIcon.Question, MessageBoxDefaultButton.Button2) != DialogResult.Yes) return;
                if (Cancelled != null) Cancelled();
            };
            skip = Theme.Button("Skip: start now", false);
            skip.Location = new Point(276, 186); skip.Width = 158;
            skip.Visible = false;
            // Said before, not after (0.8.3's "compile while playing" did not say what that costs).
            skip.Click += delegate
            {
                if (MessageBox.Show(this, "Start the game now?\n\nThe pipelines not compiled yet are compiled while you play. Until each is ready, what it draws is left out (objects and effects can be missing) and the frame rate is low. What is compiled is kept for the next start.",
                        "foxhound-Kestrel", MessageBoxButtons.YesNo, MessageBoxIcon.Question, MessageBoxDefaultButton.Button2) != DialogResult.Yes) return;
                skip.Enabled = false;
                if (Skipped != null) Skipped();
            };
            Controls.AddRange(new Control[] { head, stage, bar, detail, skip, cancel });
        }

        // done < 0 or total <= 0: no known end (the bar runs to and fro).
        // The pipelines can be left to the run (it compiles what is missing while playing).
        public void CanSkip(bool can) { skip.Visible = can; skip.Enabled = can; }

        public void Show_(string stageText, string detailText, int done, int total)
        {
            stage.Text = stageText;
            detail.Text = detailText;
            if (total > 0 && done >= 0)
            {
                bar.Style = ProgressBarStyle.Continuous;
                bar.Maximum = total; bar.Value = Math.Min(done, total);
            }
            else bar.Style = ProgressBarStyle.Marquee;
        }
    }

    // The settings while playing (F1).
    // The keyboard and mouse controls: %LOCALAPPDATA%\foxhound-kestrel\controls.txt. The game reads it
    // (VICTORY_CONTROLS_FILE) when it starts and again within half a second of every change.
    // Lines "<function> <key> <key>" (virtual keys in hex, 0 for none), "mouse 0|1",
    // "sensitivity <x>", "invert_y 0|1", "deadzone <x>", "curve <x>", "full_at <n>". A gamepad works beside them.
    class ControlSet
    {
        public static readonly string FilePath = Path.Combine(Store.Dir, "controls.txt");
        public static readonly string[] Names = {
            "menu", "view", "a", "b", "x", "y", "up", "down", "left", "right", "lb", "rb",
            "ls", "rs", "lt", "rt", "move_up", "move_down", "move_left", "move_right",
            "look_up", "look_down", "look_left", "look_right",
        };
        public static readonly string[] Labels = {
            "Menu (Start)", "View (Back)", "A", "B", "X", "Y", "D-pad up", "D-pad down", "D-pad left", "D-pad right",
            "Left bumper (LB)", "Right bumper (RB)", "Left stick click (LS)", "Right stick click (RS)",
            "Left trigger (LT)", "Right trigger (RT)", "Move forward", "Move back", "Move left", "Move right",
            "Look up", "Look down", "Look left", "Look right",
        };
        // The same as the game's own defaults (gameinput.rs, FUNCTIONS).
        static readonly int[] Defaults = {
            0x1B, 0, 0x09, 0, 0x0D, 0x20, 0x08, 0, 0x58, 0, 0x59, 0, 0x26, 0, 0x28, 0, 0x25, 0, 0x27, 0,
            0x51, 0, 0x45, 0, 0x46, 0x10, 0x48, 0x04, 0x5A, 0x02, 0x43, 0x01,
            0x57, 0, 0x53, 0, 0x41, 0, 0x44, 0, 0x49, 0, 0x4B, 0, 0x4A, 0, 0x4C, 0,
        };
        public readonly int[] Keys = new int[48];
        public bool Mouse = true;
        public double Sensitivity = 1.0;
        public bool InvertY;
        public double Deadzone = 0.2;
        // The mouse's response: the curve's power (1: a straight line, as before) and the counts a
        // second that turn the camera at full speed (1200, as before) (gameinput.rs, mouse_stick).
        public double Curve = 1.0;
        public double FullAt = 1200;

        public ControlSet() { Reset(); }

        public void Reset()
        {
            Array.Copy(Defaults, Keys, Keys.Length);
            Mouse = true; Sensitivity = 1.0; InvertY = false; Deadzone = 0.2; Curve = 1.0; FullAt = 1200;
        }

        public static ControlSet Load()
        {
            ControlSet c = new ControlSet();
            if (!File.Exists(FilePath)) return c;
            try
            {
                foreach (string line in File.ReadAllLines(FilePath))
                {
                    string[] w = line.Split(new char[] { ' ', '\t' }, StringSplitOptions.RemoveEmptyEntries);
                    if (w.Length < 2) continue;
                    double v;
                    if (w[0] == "mouse") c.Mouse = w[1] != "0";
                    else if (w[0] == "invert_y") c.InvertY = w[1] == "1";
                    else if (w[0] == "sensitivity" && double.TryParse(w[1], NumberStyles.Float, CultureInfo.InvariantCulture, out v)) c.Sensitivity = v;
                    else if (w[0] == "deadzone" && double.TryParse(w[1], NumberStyles.Float, CultureInfo.InvariantCulture, out v)) c.Deadzone = v;
                    else if (w[0] == "curve" && double.TryParse(w[1], NumberStyles.Float, CultureInfo.InvariantCulture, out v)) c.Curve = v;
                    else if (w[0] == "full_at" && double.TryParse(w[1], NumberStyles.Float, CultureInfo.InvariantCulture, out v)) c.FullAt = v;
                    else
                    {
                        int i = Array.IndexOf(Names, w[0]);
                        if (i < 0) continue;
                        for (int k = 0; k < 2; k++)
                        {
                            int key = 0;
                            if (k + 1 < w.Length) int.TryParse(w[k + 1], NumberStyles.HexNumber, CultureInfo.InvariantCulture, out key);
                            c.Keys[2 * i + k] = key & 0xFF;
                        }
                    }
                }
            }
            catch (IOException) { }
            return c;
        }

        public void Save()
        {
            StringBuilder b = new StringBuilder();
            for (int i = 0; i < Names.Length; i++)
                b.AppendFormat(CultureInfo.InvariantCulture, "{0} {1:X2} {2:X2}\n", Names[i], Keys[2 * i], Keys[2 * i + 1]);
            b.AppendFormat(CultureInfo.InvariantCulture, "mouse {0}\nsensitivity {1:0.##}\ninvert_y {2}\ndeadzone {3:0.##}\ncurve {4:0.##}\nfull_at {5:0}\n",
                Mouse ? 1 : 0, Sensitivity, InvertY ? 1 : 0, Deadzone, Curve, FullAt);
            try { Directory.CreateDirectory(Store.Dir); File.WriteAllText(FilePath, b.ToString()); }
            catch (IOException) { }
        }

        public static string KeyName(int vk)
        {
            switch (vk)
            {
                case 0: return "-";
                case 0x01: return "Mouse left";
                case 0x02: return "Mouse right";
                case 0x04: return "Mouse middle";
                case 0x05: return "Mouse side 1";
                case 0x06: return "Mouse side 2";
                case 0x08: return "Backspace";
                case 0x09: return "Tab";
                case 0x0D: return "Enter";
                case 0x10: return "Shift";
                case 0x11: return "Ctrl";
                case 0x12: return "Alt";
                case 0x14: return "Caps Lock";
                case 0x1B: return "Esc";
                case 0x20: return "Space";
                case 0x21: return "Page Up";
                case 0x22: return "Page Down";
                case 0x23: return "End";
                case 0x24: return "Home";
                case 0x25: return "Left";
                case 0x26: return "Up";
                case 0x27: return "Right";
                case 0x28: return "Down";
                case 0x2D: return "Insert";
                case 0x2E: return "Delete";
            }
            if ((vk >= 0x30 && vk <= 0x39) || (vk >= 0x41 && vk <= 0x5A)) return ((char)vk).ToString();
            if (vk >= 0x60 && vk <= 0x69) return "Num " + (vk - 0x60);
            if (vk >= 0x70 && vk <= 0x87) return "F" + (vk - 0x6F);
            return ((Keys)vk).ToString();
        }
    }

    // Keys and mouse buttons for each pad function, and the mouse's camera settings. Each change
    // is saved at once (a running game takes it within half a second).
    class ControlsForm : ScaledForm
    {
        readonly ControlSet set = ControlSet.Load();
        readonly Button[] cells = new Button[48];
        readonly Label hint;
        readonly CheckBox mouse, invert;
        readonly NumericUpDown sensitivity, curve, fullAt;
        Button listening;
        bool justBound;
        bool filling;   // (setting the boxes saves nothing)

        public ControlsForm(bool overGame)
        {
            Text = "Foxhound controls";
            FormBorderStyle = FormBorderStyle.FixedDialog; MaximizeBox = false; MinimizeBox = false;
            ShowInTaskbar = false; TopMost = overGame; KeyPreview = true;
            StartPosition = FormStartPosition.CenterParent;
            BackColor = Theme.Back; ForeColor = Theme.Text; Font = Theme.Body;
            AutoScaleMode = AutoScaleMode.None;
            Label head = Theme.Label("Controls: keyboard and mouse", Theme.Head, Theme.Text);
            head.Location = new Point(24, 16);
            hint = Theme.Label("Click a key, then press a key or a mouse button for it. Delete clears it. A gamepad works beside these.", Theme.Small, Theme.Dim);
            hint.Location = new Point(26, 54);
            Controls.AddRange(new Control[] { head, hint });
            for (int i = 0; i < 24; i++)
            {
                int col = i / 12, row = i % 12;
                int x = 24 + col * 440, y = 84 + row * 32;
                Label l = Theme.Label(ControlSet.Labels[i], Theme.Body, Theme.Text);
                l.Location = new Point(x, y + 6);
                Controls.Add(l);
                for (int k = 0; k < 2; k++)
                {
                    Button b = Theme.Button("", false);
                    b.Height = 28; b.Width = 118;
                    b.Location = new Point(x + 170 + k * 126, y);
                    b.Tag = 2 * i + k;
                    b.Click += delegate(object sender, EventArgs e) { Clicked((Button)sender); };
                    b.MouseDown += delegate(object sender, MouseEventArgs e) { Pressed((Button)sender, e); };
                    cells[2 * i + k] = b;
                    Controls.Add(b);
                }
            }
            int my = 84 + 12 * 32 + 14;
            mouse = new CheckBox(); mouse.Text = "The mouse turns the camera (the cursor is hidden over the game)";
            mouse.AutoSize = true; mouse.ForeColor = Theme.Text; mouse.Location = new Point(26, my);
            mouse.CheckedChanged += delegate { if (filling) return; set.Mouse = mouse.Checked; set.Save(); };
            Label sl = Theme.Label("Sensitivity", Theme.Body, Theme.Text);
            sl.Location = new Point(26, my + 34);
            sensitivity = new NumericUpDown();
            sensitivity.DecimalPlaces = 1; sensitivity.Increment = 0.1m; sensitivity.Minimum = 0.1m; sensitivity.Maximum = 5m;
            sensitivity.Width = 70; sensitivity.Location = new Point(110, my + 31);
            sensitivity.ValueChanged += delegate { if (filling) return; set.Sensitivity = (double)sensitivity.Value; set.Save(); };
            invert = new CheckBox(); invert.Text = "Invert vertical"; invert.AutoSize = true; invert.ForeColor = Theme.Text;
            invert.Location = new Point(210, my + 33);
            invert.CheckedChanged += delegate { if (filling) return; set.InvertY = invert.Checked; set.Save(); };
            // The response: 1 and 1200 are the straight line as before; a curve above 1 aims finer when
            // the mouse moves slowly, a higher full-speed point spreads the curve over faster movement.
            Label cl = Theme.Label("Response curve", Theme.Body, Theme.Text);
            cl.Location = new Point(26, my + 70);
            curve = new NumericUpDown();
            curve.DecimalPlaces = 1; curve.Increment = 0.1m; curve.Minimum = 0.3m; curve.Maximum = 3m;
            curve.Width = 70; curve.Location = new Point(150, my + 67);
            curve.ValueChanged += delegate { if (filling) return; set.Curve = (double)curve.Value; set.Save(); };
            Label fl = Theme.Label("Full speed at (counts/s)", Theme.Body, Theme.Text);
            fl.Location = new Point(250, my + 70);
            fullAt = new NumericUpDown();
            fullAt.DecimalPlaces = 0; fullAt.Increment = 100m; fullAt.Minimum = 200m; fullAt.Maximum = 20000m;
            fullAt.Width = 80; fullAt.Location = new Point(430, my + 67);
            fullAt.ValueChanged += delegate { if (filling) return; set.FullAt = (double)fullAt.Value; set.Save(); };
            Controls.AddRange(new Control[] { cl, curve, fl, fullAt });
            Button defaults = Theme.Button("Defaults", false);
            defaults.Width = 120; defaults.Location = new Point(24 + 880 - 254, my + 26);
            defaults.Click += delegate { set.Reset(); set.Save(); Fill(); };
            Button done = Theme.Button("Done", true);
            done.Width = 120; done.Location = new Point(24 + 880 - 120, my + 26);
            done.Click += delegate { Close(); };
            Controls.AddRange(new Control[] { mouse, sl, sensitivity, invert, defaults, done });
            ClientSize = new Size(24 + 880 + 24, my + 26 + 34 + 20 + 36);
            Fill();
        }

        void Fill()
        {
            filling = true;
            for (int n = 0; n < 48; n++) cells[n].Text = ControlSet.KeyName(set.Keys[n]);
            mouse.Checked = set.Mouse;
            sensitivity.Value = Math.Max(sensitivity.Minimum, Math.Min(sensitivity.Maximum, (decimal)set.Sensitivity));
            invert.Checked = set.InvertY;
            curve.Value = Math.Max(curve.Minimum, Math.Min(curve.Maximum, (decimal)set.Curve));
            fullAt.Value = Math.Max(fullAt.Minimum, Math.Min(fullAt.Maximum, (decimal)set.FullAt));
            filling = false;
        }

        void Clicked(Button b)
        {
            if (justBound) { justBound = false; return; }
            if (listening != null) listening.Text = ControlSet.KeyName(set.Keys[(int)listening.Tag]);
            listening = b;
            b.Text = "press a key...";
        }

        // While a key is being chosen, a mouse button pressed over it is the choice.
        void Pressed(Button b, MouseEventArgs e)
        {
            if (listening == null) return;
            int vk = e.Button == MouseButtons.Left ? 0x01 : e.Button == MouseButtons.Right ? 0x02 : e.Button == MouseButtons.Middle ? 0x04
                : e.Button == MouseButtons.XButton1 ? 0x05 : e.Button == MouseButtons.XButton2 ? 0x06 : 0;
            if (vk == 0) return;
            justBound = e.Button == MouseButtons.Left;
            Bind(vk);
        }

        void Bind(int vk)
        {
            int n = (int)listening.Tag;
            set.Keys[n] = vk;
            set.Save();
            listening.Text = ControlSet.KeyName(vk);
            listening = null;
            string also = "";
            for (int m = 0; m < 48; m++)
                if (vk != 0 && m != n && set.Keys[m] == vk) also += (also.Length > 0 ? ", " : "") + ControlSet.Labels[m / 2];
            hint.Text = also.Length > 0 ? ControlSet.KeyName(vk) + " is also: " + also + "." : "Saved.";
        }

        protected override bool ProcessCmdKey(ref Message msg, Keys keyData)
        {
            if (listening != null)
            {
                Keys k = keyData & System.Windows.Forms.Keys.KeyCode;
                if (k == System.Windows.Forms.Keys.F1 || k == System.Windows.Forms.Keys.F2)
                {
                    hint.Text = "F1 and F2 belong to the launcher (settings, frame capture).";
                    return true;
                }
                Bind(k == System.Windows.Forms.Keys.Delete ? 0 : (int)k & 0xFF);
                return true;
            }
            return base.ProcessCmdKey(ref msg, keyData);
        }
    }

    class MenuForm : ScaledForm
    {
        readonly OptionsPanel panel;
        readonly Label waiting;
        public event Action Back, Restart, Quit;
        public event Action<Opt> Changed;

        public MenuForm(Store store, Card card)
        {
            Text = "Foxhound settings";
            FormBorderStyle = FormBorderStyle.None;
            ShowInTaskbar = false; TopMost = true; KeyPreview = true;
            StartPosition = FormStartPosition.Manual;
            BackColor = Theme.Back;
            AutoScaleMode = AutoScaleMode.None;
            ClientSize = new Size(680, 520);
            Padding = new Padding(1);
            Label head = Theme.Label("Settings", Theme.Head, Theme.Text);
            head.Location = new Point(28, 20);
            Label note = Theme.Label("F1 or Esc: back to the game. The game keeps running behind this menu.", Theme.Small, Theme.Dim);
            note.Location = new Point(30, 58);
            // The rows (in their groups, taller than a 1080p screen at 125 %) scroll; the explanation and the buttons stay.
            Label hint = new Label();
            hint.Font = Theme.Small; hint.ForeColor = Theme.Dim; hint.BackColor = Theme.Back;
            hint.Text = "Click a row's name to read what it does.";
            panel = new OptionsPanel(store, card, true, 624, hint);
            panel.Location = new Point(0, 0);
            panel.Changed += delegate(Opt o) { Count(); if (Changed != null) Changed(o); };
            // (Below the rows: the explanation, the notes and the buttons, 180 units; Scaling.Fit measures against the
            // working area, so this does too, with a margin.)
            const int bar = 20, below = 180;
            Rectangle work = Screen.FromPoint(Cursor.Position).WorkingArea;
            int room = Math.Max(240, (int)(work.Height / (Scaling.Dpi / 96f)) - 88 - below - 24);
            Panel scroll = new Panel();
            scroll.AutoScroll = true; scroll.BackColor = Theme.Back;
            scroll.Location = new Point(28, 88);
            scroll.Size = new Size(624 + bar, Math.Min(panel.Height + 4, room));
            scroll.Controls.Add(panel);
            int y = 88 + scroll.Height + 6;
            hint.Location = new Point(30, y); hint.Size = new Size(624, 64);
            hint.AutoEllipsis = true;
            waiting = Theme.Label("", Theme.Small, Theme.Accent);
            waiting.Location = new Point(30, y + 66);
            Label other = Theme.Label("Game folder, title profile, SDK folders and further switches: in the launcher window, after quitting.", Theme.Small, Theme.Dim);
            other.Location = new Point(30, y + 86);
            int by = y + 114;
            Button back = Theme.Button("Back to the game", true);
            back.Location = new Point(28, by); back.Width = 160;
            Button keys = Theme.Button("Controls", false);
            keys.Location = new Point(198, by); keys.Width = 130;
            keys.Click += delegate { using (ControlsForm f = new ControlsForm(true)) f.ShowDialog(this); };
            back.Click += delegate { if (Back != null) Back(); };
            Button restart = Theme.Button("Restart the game", false);
            restart.Location = new Point(338, by); restart.Width = 150;
            restart.Click += delegate
            {
                if (Ask("Restart the game now?\n\nSettings marked \"after restart\" take effect. Progress since the last save is lost.") && Restart != null) Restart();
            };
            Button quit = Theme.Button("Quit the game", false);
            quit.Location = new Point(498, by); quit.Width = 154;
            quit.Click += delegate
            {
                if (Ask("Quit the game?\n\nProgress since the last save is lost.") && Quit != null) Quit();
            };
            Controls.AddRange(new Control[] { head, note, scroll, hint, waiting, other, back, keys, restart, quit });
            ClientSize = new Size(28 + 624 + bar + 20, by + 34 + 26);
            KeyDown += delegate(object sender, KeyEventArgs e) { if ((e.KeyCode == Keys.Escape || e.KeyCode == Keys.F1) && Back != null) Back(); };
            Paint += delegate(object sender, PaintEventArgs e)
            {
                using (Pen p = new Pen(Theme.Accent)) e.Graphics.DrawRectangle(p, 0, 0, Width - 1, Height - 1);
            };
            Count();
        }

        bool Ask(string text)
        {
            return MessageBox.Show(this, text, "foxhound-Kestrel", MessageBoxButtons.YesNo, MessageBoxIcon.Question, MessageBoxDefaultButton.Button2) == DialogResult.Yes;
        }

        void Count()
        {
            int n = panel.WaitingForRestart();
            waiting.Text = n == 0 ? "" : n == 1 ? "1 changed setting takes effect after a restart of the game." : n + " changed settings take effect after a restart of the game.";
        }

        public void Refill() { panel.Fill(); Count(); }
    }

    // A question with buttons of its own (the first is the suggested one) and, optionally, a box to tick.
    class ChoiceForm : ScaledForm
    {
        int picked = -1;
        readonly CheckBox box;

        ChoiceForm(string title, string text, string[] buttons, string check)
        {
            Text = title;
            FormBorderStyle = FormBorderStyle.FixedDialog;
            MaximizeBox = false; MinimizeBox = false; ShowInTaskbar = false;
            StartPosition = FormStartPosition.CenterParent;
            BackColor = Theme.Back;
            AutoScaleMode = AutoScaleMode.None;
            const int w = 560, x = 22;
            float k = Scaling.Dpi / 96f;
            Label l = Theme.Label(text, Theme.Body, Theme.Text);
            l.AutoSize = false;
            int h = (int)Math.Ceiling(TextRenderer.MeasureText(text, Theme.Body, new Size((int)(w * k), 0), TextFormatFlags.WordBreak).Height / k) + 10;
            l.Location = new Point(x, 18); l.Size = new Size(w, h);
            Controls.Add(l);
            int y = 18 + h + 8;
            if (check != null)
            {
                box = new CheckBox();
                box.Text = check; box.AutoSize = true; box.Font = Theme.Small; box.ForeColor = Theme.Dim;
                box.Location = new Point(x, y);
                Controls.Add(box);
                y += 30;
            }
            int bx = x + w;
            for (int i = buttons.Length - 1; i >= 0; i--)
            {
                Button b = Theme.Button(buttons[i], i == 0);
                int bw = Math.Max(110, (int)Math.Ceiling(TextRenderer.MeasureText(buttons[i], b.Font).Width / k) + 30);
                bx -= bw;
                b.Location = new Point(bx, y); b.Width = bw;
                bx -= 10;
                int n = i;
                b.Click += delegate { picked = n; Close(); };
                Controls.Add(b);
                if (i == 0) AcceptButton = b;
            }
            ClientSize = new Size(w + 2 * x, y + 34 + 18);
        }

        // The button pressed (its index), -1 when the window was closed.
        public static int Ask(IWin32Window owner, string title, string text, string[] buttons, string check, out bool ticked)
        {
            using (ChoiceForm f = new ChoiceForm(title, text, buttons, check))
            {
                f.ShowDialog(owner);
                ticked = f.box != null && f.box.Checked;
                return f.picked;
            }
        }
    }

    // "All settings": every row in its group, the folders, further switches and the recommended settings.
    class SettingsForm : ScaledForm
    {
        readonly MainForm main;
        readonly Store store;
        readonly Card card;
        readonly OptionsPanel panel;
        readonly TextBox streamlineBox, fidelityfxBox, cacheBox, extraBox;
        readonly Label hint, status;
        public event Action Changed;

        public SettingsForm(MainForm main, Store store, Card card)
        {
            this.main = main; this.store = store; this.card = card;
            Text = "Foxhound: all settings";
            FormBorderStyle = FormBorderStyle.FixedSingle;
            MaximizeBox = false; MinimizeBox = false; ShowInTaskbar = false;
            StartPosition = FormStartPosition.CenterParent;
            BackColor = Theme.Back;
            AutoScaleMode = AutoScaleMode.None;
            const int w = 640, x = 24, bottom = 128, bar = 20;
            Panel scroll = new Panel();
            scroll.AutoScroll = true; scroll.BackColor = Theme.Back; scroll.Location = new Point(0, 0);
            hint = new Label();
            hint.Font = Theme.Small; hint.ForeColor = Theme.Dim; hint.BackColor = Theme.Back;
            hint.Text = "Click a row's name to read what it does.";
            int y = 14;
            Label head = Theme.Label("All settings", Theme.Head, Theme.Text);
            head.Location = new Point(x, y);
            Button rec = Theme.Button("Recommended settings...", false);
            rec.Location = new Point(x + w - 196, y + 6); rec.Size = new Size(196, 30);
            scroll.Controls.Add(head); scroll.Controls.Add(rec);
            y += 46;
            Label sub = Theme.Label("Each row's name explains it when clicked. A greyed row says why it does not apply now.", Theme.Small, Theme.Dim);
            sub.Location = new Point(x + 2, y);
            scroll.Controls.Add(sub);
            y += 30;
            panel = new OptionsPanel(store, card, false, w, hint);
            panel.Location = new Point(x, y);
            panel.Changed += delegate(Opt o) { Fire(); };
            scroll.Controls.Add(panel);
            y += panel.Height + 10;
            rec.Click += delegate
            {
                if (Recommended.Ask(this, store, card, false, null)) { panel.Fill(); status.Text = "The recommended settings are set."; Fire(); }
            };
            Theme.Section(scroll, "Folders", x, y, w);
            y += 36;
            streamlineBox = PathRow(scroll, "Streamline SDK", x, y, w, PickStreamline);
            y += 34;
            fidelityfxBox = PathRow(scroll, "FidelityFX SDK", x, y, w, PickFidelityFx);
            y += 34;
            cacheBox = PathRow(scroll, "Cache folder", x, y, w, PickCache);
            // What Getting ready made: other builds' translated shaders, or this build's
            // translations and pipelines so that they are made again. Asked before anything goes;
            // never the saves.
            cacheBox.Width -= 112;
            Button caches = Theme.Button("Caches...", false);
            caches.Location = new Point(x + w - 88 - 108, y - 1); caches.Size = new Size(100, 28);
            caches.Click += delegate { CleanUpCaches(); };
            scroll.Controls.Add(caches);
            y += 34;
            Label folderNote = Theme.Label("NVIDIA's Streamline SDK (for DLSS) and AMD's FidelityFX SDK (for FSR) are downloaded by you; folders named streamline or fidelityfx beside foxhound-Kestrel.exe are found by themselves. The cache holds translated shaders and pipelines (several GB): another drive when C: is short of room.", Theme.Small, Theme.Dim);
            folderNote.AutoSize = false; folderNote.Location = new Point(x, y); folderNote.Size = new Size(w, 50);
            scroll.Controls.Add(folderNote);
            y += 58;
            Theme.Section(scroll, "Further switches", x, y, w);
            y += 36;
            extraBox = new TextBox();
            extraBox.Multiline = true; extraBox.ScrollBars = ScrollBars.Vertical; extraBox.AcceptsReturn = true;
            extraBox.BackColor = Theme.Panel; extraBox.ForeColor = Theme.Text; extraBox.BorderStyle = BorderStyle.FixedSingle;
            extraBox.Font = Scaling.Font("Consolas", 9f);
            extraBox.Location = new Point(x, y); extraBox.Size = new Size(w, 96);
            extraBox.Text = store.Get("extra", "").Replace("\n", "\r\n");
            extraBox.Enter += delegate { hint.Text = "Further switches: one NAME=value a line, for example AMBIENT=0.6 (VICTORY_ is put in front). They override the rows above. The manual lists every switch."; };
            extraBox.Leave += delegate { SaveExtra(); Fire(); };
            scroll.Controls.Add(extraBox);
            y += 102;
            Label extraNote = Theme.Label("One NAME=value a line, for example AMBIENT=0.6 (VICTORY_ is put in front). They override the rows above. TITLE_PROFILE_DIR and BCPACK_TABLES set here reach the profile check too.", Theme.Small, Theme.Dim);
            extraNote.AutoSize = false; extraNote.Location = new Point(x, y); extraNote.Size = new Size(w, 34);
            scroll.Controls.Add(extraNote);
            y += 42;
            // The rows scroll; the explanation and the buttons stay. As tall as the screen allows.
            Rectangle work = Screen.FromPoint(Cursor.Position).WorkingArea;
            float k = Scaling.Dpi / 96f;
            int room = Math.Max(240, (int)(work.Height / k) - 70 - bottom);
            int scrollH = Math.Min(y, room);
            int width = w + 2 * x + bar;
            scroll.Size = new Size(width, scrollH);
            Panel line = new Panel();
            line.BackColor = Theme.Line; line.Location = new Point(0, scrollH); line.Size = new Size(width, 1);
            hint.Location = new Point(x, scrollH + 8); hint.Size = new Size(w + bar - 4, 64);
            hint.AutoEllipsis = true;
            status = Theme.Label("", Theme.Small, Theme.Accent);
            status.AutoSize = false; status.Location = new Point(x, scrollH + 76); status.Size = new Size(w - 350, 44);
            Button shortcut = Theme.Button("Desktop shortcut", false);
            shortcut.Location = new Point(x + w + bar - 340, scrollH + 80); shortcut.Width = 150;
            shortcut.Click += delegate { status.Text = MainForm.MakeShortcut(main.Here) ? "A shortcut to this launcher is on the desktop." : "The shortcut could not be made."; };
            Button done = Theme.Button("Done", true);
            done.Location = new Point(x + w + bar - 180, scrollH + 80); done.Width = 180;
            done.Click += delegate { Close(); };
            CancelButton = done;
            Controls.AddRange(new Control[] { scroll, line, hint, status, shortcut, done });
            ClientSize = new Size(width, scrollH + bottom);
            FormClosing += delegate { SaveExtra(); };
            ShowPaths();
        }

        void Fire() { if (Changed != null) Changed(); }

        void SaveExtra()
        {
            store.Set("extra", extraBox.Text.Replace("\r", ""));
            store.Save();
        }

        TextBox PathRow(Control parent, string label, int x, int y, int w, Action pick)
        {
            Label l = Theme.Label(label, Theme.Body, Theme.Text);
            l.Location = new Point(x, y + 5);
            TextBox t = new TextBox();
            t.ReadOnly = true; t.TabStop = false; t.BackColor = Theme.Panel; t.ForeColor = Theme.Text; t.BorderStyle = BorderStyle.FixedSingle;
            t.Font = Theme.Body;
            t.Location = new Point(x + 140, y + 1); t.Width = w - 140 - 96;
            Button b = Theme.Button("Change...", false);
            b.Location = new Point(x + w - 88, y - 1); b.Size = new Size(88, 28);
            b.Click += delegate { pick(); };
            parent.Controls.AddRange(new Control[] { l, t, b });
            return t;
        }

        void ShowPaths()
        {
            string sl = Settings.StreamlineDir(store);
            streamlineBox.Text = sl.Length > 0 ? sl : "(not set: no DLSS)";
            string ffx = Settings.FidelityFxDir(store);
            fidelityfxBox.Text = ffx.Length > 0 ? ffx : "(not set: no FSR)";
            string cache = Settings.CacheDir(store);
            cacheBox.Text = cache.Length > 0 ? cache : "(default: " + Settings.DefaultCacheDir + ")";
        }

        void Changed_()
        {
            ShowPaths();
            panel.Fill();
            Fire();
        }

        void PickStreamline()
        {
            string asked = FolderForm.Ask(this, "The folder of NVIDIA's Streamline SDK (the one you downloaded from NVIDIA and unpacked; its bin\\x64 holds sl.interposer.dll).", store.Get("streamline_dir", ""), false);
            if (asked == null) return;
            string found = Directory.Exists(asked) ? Settings.InterposerFolder(asked, 3) : null;
            if (found == null)
            {
                MessageBox.Show(this, "No sl.interposer.dll in that folder or below it.", "foxhound-Kestrel", MessageBoxButtons.OK, MessageBoxIcon.Warning);
                return;
            }
            store.Set("streamline_dir", found);
            if (store.Get("dlss", "off") == "off" && store.Get("dlss_off_no_folder", "") == "1") store.Set("dlss", "balanced");
            store.Set("dlss_off_no_folder", "");
            store.Save();
            string why = Settings.DlssWhy(store, card);
            status.Text = why == null ? "Streamline SDK set: DLSS can be used." : "Streamline SDK set. DLSS: " + Settings.Lower(why) + ".";
            Changed_();
        }

        void PickFidelityFx()
        {
            string asked = FolderForm.Ask(this, "The folder of AMD's FidelityFX SDK (downloaded from AMD's GPUOpen and unpacked), or the folder holding its amd_fidelityfx_*_dx12.dll files.", store.Get("fidelityfx_dir", ""), false);
            if (asked == null) return;
            string found = Directory.Exists(asked) ? Settings.FfxFolder(asked, 4) : null;
            string why = found == null ? "no amd_fidelityfx_upscaler_dx12.dll or amd_fidelityfx_framegeneration_dx12.dll in that folder or below it" : Settings.FfxProblem(found);
            if (why != null)
            {
                MessageBox.Show(this, "That folder cannot serve FSR: " + why + ".", "foxhound-Kestrel", MessageBoxButtons.OK, MessageBoxIcon.Warning);
                return;
            }
            store.Set("fidelityfx_dir", found);
            store.Save();
            bool up = Settings.FfxProblem(found, Settings.FfxUpscaler) == null, fg = Settings.FfxProblem(found, Settings.FfxFrameGen) == null;
            status.Text = "FidelityFX SDK set. FSR upscaling: " + (up ? "its DLL is there" : "its DLL is missing") + "; FSR frame generation: " + (fg ? "its DLLs are there" : "its DLLs are missing") + ".";
            Changed_();
        }

        void PickCache()
        {
            string asked = FolderForm.Ask(this, "A folder for Foxhound's caches (translated shaders, pipelines: several GB). They are made again there on the next start (once). The old folder (" + Settings.DefaultCacheDir + " unless changed before) can then be deleted by hand. Choose the default folder to go back.", store.Get("cache_dir", ""), true);
            if (asked == null) return;
            string chosen;
            try { chosen = Path.GetFullPath(asked); Directory.CreateDirectory(chosen); }
            catch (Exception) { MessageBox.Show(this, "That folder cannot be used:\n" + asked, "foxhound-Kestrel", MessageBoxButtons.OK, MessageBoxIcon.Warning); return; }
            bool isDefault = string.Equals(chosen.TrimEnd(Path.DirectorySeparatorChar), Settings.DefaultCacheDir.TrimEnd(Path.DirectorySeparatorChar), StringComparison.OrdinalIgnoreCase);
            store.Set("cache_dir", isDefault ? "" : chosen);
            store.Save();
            Changed_();
        }

        static string Gb(long bytes)
        {
            return bytes >= (1L << 30) ? string.Format("{0:0.0} GB", bytes / (double)(1L << 30)) : string.Format("{0:0} MB", bytes / (double)(1L << 20));
        }

        // "Caches...": what each choice would remove is listed first (apps\victory\src\caches.rs):
        // `victory caches` the translated shaders of other builds; `--start-over` this build's
        // translations and the pipelines compiled from the record of the game's pipelines, so that
        // the next Play makes them all again; `--everything` also the record, every build's
        // translations and the patched images (the next start is a first start). After the
        // player picks one, the same with `--delete`. The data folder (the saves) is never touched.
        void CleanUpCaches()
        {
            if (main.Busy) { status.Text = "Close the game first."; return; }
            if (!File.Exists(main.Victory)) { status.Text = "victory.exe is not beside this launcher. Keep the files of the release together."; return; }
            Directory.CreateDirectory(Store.LogDir);
            string log = Path.Combine(Store.LogDir, "caches.log");
            SaveExtra();
            Dictionary<string, string> env = Settings.Environment_(store, card, main.Here);
            string[] modes = { "caches", "caches --start-over", "caches --start-over --everything" };
            long[] size = new long[3];
            long[] count = new long[3];
            Cursor = Cursors.WaitCursor;
            try
            {
                for (int m = 0; m < modes.Length; m++)
                {
                    int at = m;
                    int listed = main.RunTool(modes[m], env, log, delegate(string line)
                    {
                        string[] parts = line.Split(' ');
                        long a, b;
                        if (parts.Length == 3 && parts[0] == "total" && long.TryParse(parts[1], out a) && long.TryParse(parts[2], out b))
                            lock (size) { size[at] = a; count[at] = b; }
                    });
                    if (listed != 0) { status.Text = "The caches could not be looked at (see caches.log under Logs)."; return; }
                }
            }
            finally { Cursor = Cursors.Default; }
            string where = Settings.CacheDir(store).Length > 0 ? Settings.CacheDir(store) : Settings.DefaultCacheDir;
            string text = "The cache folder " + where + " holds what Getting ready makes: the game's shaders translated for this PC and its pipelines compiled for your graphics card. Your saves and settings are kept whatever you pick.\n\n" +
                (count[0] > 0 ? "Clear old builds: the translated shaders of other Foxhound versions, " + Gb(size[0]) + ". This version does not use them; an older version started again translates its shaders again.\n\n" : "") +
                "Prepare again: this version's translated shaders and compiled pipelines, " + Gb(size[1]) + ". The next Play translates and compiles them all again: a few minutes for the shaders, much longer for the pipelines (\"Skip\" starts the game sooner). For a picture or frame rate that went wrong after an update, or caches you think are damaged.\n\n" +
                "Start fresh: all of these, the list of the game's pipelines and the patched copies of its program, " + Gb(size[2]) + ". The next start is a first start.";
            List<string> buttons = new List<string>();
            if (count[0] > 0) buttons.Add("Clear old builds");
            buttons.Add("Prepare again");
            buttons.Add("Start fresh");
            buttons.Add("Cancel");
            bool unused;
            int pick = ChoiceForm.Ask(this, "Foxhound: caches", text, buttons.ToArray(), null, out unused);
            string choice = pick < 0 ? "Cancel" : buttons[pick];
            int mode = choice == "Clear old builds" ? 0 : choice == "Prepare again" ? 1 : choice == "Start fresh" ? 2 : -1;
            if (mode < 0) return;
            long[] freed = new long[2];
            List<string> kept = new List<string>();
            Cursor = Cursors.WaitCursor;
            int code;
            try
            {
                code = main.RunTool(modes[mode] + " --delete", env, log, delegate(string line)
                {
                    string[] parts = line.Split(' ');
                    long a, b;
                    if (parts.Length == 3 && parts[0] == "deleted" && long.TryParse(parts[1], out a) && long.TryParse(parts[2], out b))
                        lock (freed) { freed[0] = a; freed[1] = b; }
                    else if (parts.Length >= 2 && parts[0] == "kept") lock (kept) kept.Add(parts[1]);
                });
            }
            finally { Cursor = Cursors.Default; }
            // The next Play translates the shaders again (its stamp says what was prepared).
            if (mode > 0) { try { File.Delete(Path.Combine(Store.Dir, "prepared.txt")); } catch (Exception) { } }
            if (code != 0) { status.Text = "The caches could not be removed (see caches.log under Logs)."; return; }
            status.Text = "Freed " + Gb(freed[0]) + "." + (mode > 0 ? " The next Play prepares everything again." : "") +
                (kept.Count > 0 ? " " + kept.Count + " item(s) were in use or read only and are kept (see caches.log)." : "");
        }
    }

    // The launcher's window: three steps (the game's folder, the title profile, the settings) and Play. Every option is
    // under "All settings"; the window itself shows only what an average player needs, and what is missing.
    class MainForm : ScaledForm
    {
        readonly Store store = Store.Load();
        readonly Card card = Card.Detect();
        readonly string here = Path.GetDirectoryName(Application.ExecutablePath);
        readonly TextBox gameBox;
        readonly Label gameNote, profileState, profileNote, summary, summaryWarn, status;
        readonly Label[] steps = new Label[3];
        readonly Button loadProfile, play;
        readonly ComboBox presetBox, displayBox;
        readonly System.Windows.Forms.Timer watch = new System.Windows.Forms.Timer();
        bool filling;

        LoadingForm loading;
        MenuForm menu;
        Process game;          // the running title
        Process tool;          // a preparing tool
        volatile bool cancelled;
        StreamWriter log;
        string logPath = "";
        IntPtr window = IntPtr.Zero;
        bool quitting;
        bool checking;         // victory.exe is asked about the title profile
        string foundProfile;   // a profile file found where the engine does not look (Downloads, Desktop)
        bool playWhenReady;    // --play: start once the first profile check is done
        readonly bool hadChoices;   // launcher.ini held choices of the player's when this window opened
        bool userChose;        // the player chose something in this window

        internal string Victory { get { return Path.Combine(here, Settings.Diag(store) ? "victory-diag.exe" : "victory.exe"); } }
        internal string Here { get { return here; } }
        internal bool Busy { get { return game != null || loading != null; } }

        readonly bool playAtOnce;
        readonly bool prepareOnly;

        // The settings' version this launcher writes: a launcher.ini without it is from 0.8.3 or before.
        const string SettingsVersion = "2";

        const string Welcome =
            "Welcome to Foxhound.\n\n" +
            "Three steps:\n" +
            "1. Choose the folder of your copy of the game (next).\n" +
            "2. Add the title profile: put profile.toml and bcpack-tables.bin beside foxhound-Kestrel.exe, or press \"Load title profile...\".\n" +
            "3. Press Play. The settings are chosen for this PC; the preset and \"All settings\" change them.";

        const string ProfileHelpText =
            "The title profile is two files supplied separately from foxhound-Kestrel: profile.toml and bcpack-tables.bin. They tell foxhound-Kestrel what it needs to know about the game: where its output size, upscaler and frame rate are set, which of its shaders need fixes, and the table that unpacks its BCPack textures.\n\n" +
            "To use them, do one of these:\n" +
            "- Put both files beside foxhound-Kestrel.exe (or in a folder inside it, or beside the game's .exe), then press Play or restart foxhound-Kestrel.\n" +
            "- Or press \"Load title profile...\" and choose profile.toml (keep bcpack-tables.bin beside it). They are checked against your game and copied to Foxhound's own folder.\n\n" +
            "Without them the game still starts, but: no 1440p or ultrawide output (the Series X profile runs at the game's own 4K output), no DLSS, FSR or frame generation, no 40 or 60 fps, textures packed with BCPack show flat grey, lit rooms and places flood with white glare (the light estimate needs the profile), and some known shader faults are not fixed.";

        // Arguments: --game <folder or executable> sets the game folder; --play starts at once
        // with the saved settings (for a shortcut that skips this window); --prepare translates the
        // shaders and compiles the pipelines with the saved settings, then closes without starting
        // the game.
        public MainForm(string[] args)
        {
            hadChoices = store.Has("resolution") || store.Has("dlss") || store.Has("fps") || store.Has("framegen") || store.Has("vram");
            string requestedStreamline = null;
            for (int n = 0; n < args.Length; n++)
            {
                if (args[n] == "--play") playAtOnce = true;
                else if (args[n] == "--prepare") { playAtOnce = true; prepareOnly = true; }
                else if (args[n] == "--game" && n + 1 < args.Length)
                {
                    string given = args[++n];
                    string exe = File.Exists(given) ? given : Directory.Exists(given) ? Settings.FindExecutable(given) : null;
                    if (exe != null) { store.Set("game_exe", Path.GetFullPath(exe)); store.Save(); }
                }
                else if (args[n] == "--streamline" || args[n] == "--streamline-dir")
                {
                    // The Streamline SDK's folder (or its bin\x64) without the folder picker (foxhound#162);
                    // checked after the loop (PR #293 by Yoshi-233): a missing or wrong folder keeps the saved
                    // one, says why, and with --play or --prepare ends with exit code 1.
                    requestedStreamline = n + 1 < args.Length && !args[n + 1].StartsWith("--", StringComparison.Ordinal)
                        ? args[++n] : "";
                }
            }
            bool invalidStreamline = false;
            if (requestedStreamline != null)
            {
                string found = Directory.Exists(requestedStreamline) ? Settings.InterposerFolder(Path.GetFullPath(requestedStreamline), 3) : null;
                invalidStreamline = found == null;
                if (!invalidStreamline)
                {
                    store.Set("streamline_dir", found);
                    if (store.Get("dlss", "off") == "off" && store.Get("dlss_off_no_folder", "") == "1") store.Set("dlss", "balanced");
                    store.Set("dlss_off_no_folder", "");
                    store.Save();
                }
            }
            if (!invalidStreamline && !store.Has("dlss") && Settings.StreamlineDir(store).Length == 0) FindStreamline();
            if (Settings.FidelityFxDir(store).Length == 0) FindFidelityFx();
            Settings.Normalize(store, card);
            store.Save();

            Text = "foxhound-Kestrel";
            FormBorderStyle = FormBorderStyle.FixedSingle;
            MaximizeBox = false;
            StartPosition = FormStartPosition.CenterScreen;
            BackColor = Theme.Back;
            AutoScaleMode = AutoScaleMode.None;
            const int w = 640, x = 28, field = 110;
            Label head = Theme.Label("foxhound-Kestrel", Theme.Head, Theme.Text);
            head.Location = new Point(x, 16);
            Label version = Theme.Label("version " + Application.ProductVersion, Theme.Small, Theme.Dim);
            version.AutoSize = false; version.TextAlign = ContentAlignment.TopRight;
            version.Location = new Point(x + w - 220, 28); version.Size = new Size(220, 18);
            Label sub = Theme.Label("Runs Xbox Series games from a copy you own. No game files are included.", Theme.Small, Theme.Dim);
            sub.Location = new Point(x + 2, 54);
            Controls.AddRange(new Control[] { head, version, sub });
            int y = 88;

            // 1: the game.
            steps[0] = Theme.Section(this, "1   Game folder", x, y, w);
            y += 36;
            gameBox = new TextBox();
            gameBox.ReadOnly = true; gameBox.BackColor = Theme.Panel; gameBox.ForeColor = Theme.Text; gameBox.BorderStyle = BorderStyle.FixedSingle;
            gameBox.Font = Theme.Body;
            // (Not a tab stop: focused first, its whole path showed selected, scrolled to its end.)
            gameBox.TabStop = false;
            gameBox.Location = new Point(x, y + 1); gameBox.Width = w - 100;
            Button change = Theme.Button("Change...", false);
            change.Location = new Point(x + w - 88, y - 1); change.Size = new Size(88, 28);
            change.Click += delegate { PickGame(); };
            y += 32;
            gameNote = Theme.Label("", Theme.Small, Theme.Dim);
            gameNote.AutoSize = false; gameNote.Location = new Point(x, y); gameNote.Size = new Size(w, 18);
            y += 30;
            Controls.AddRange(new Control[] { gameBox, change, gameNote });

            // 2: the title profile.
            steps[1] = Theme.Section(this, "2   Title profile", x, y, w);
            y += 36;
            profileState = Theme.Label("", Theme.Strong, Theme.Dim);
            profileState.AutoSize = false; profileState.Location = new Point(x, y + 3); profileState.Size = new Size(w - 300, 24);
            profileState.AutoEllipsis = true;
            Button help = Theme.Button("What is this?", false);
            help.Location = new Point(x + w - 290, y - 1); help.Size = new Size(118, 28);
            help.Click += delegate { MessageBox.Show(this, ProfileHelpText, "The title profile", MessageBoxButtons.OK, MessageBoxIcon.Information); };
            loadProfile = Theme.Button("Load title profile...", false);
            loadProfile.Location = new Point(x + w - 164, y - 1); loadProfile.Size = new Size(164, 28);
            loadProfile.Click += delegate { if (foundProfile != null) Install(foundProfile); else LoadProfile(); };
            y += 32;
            profileNote = Theme.Label("", Theme.Small, Theme.Dim);
            profileNote.AutoSize = false; profileNote.Location = new Point(x, y); profileNote.Size = new Size(w, 50);
            profileNote.AutoEllipsis = true;
            y += 58;
            Controls.AddRange(new Control[] { profileState, help, loadProfile, profileNote });

            // 3: the settings.
            steps[2] = Theme.Section(this, "3   Settings", x, y, w);
            y += 36;
            Label presetLabel = Theme.Label("Preset", Theme.Body, Theme.Text);
            presetLabel.Location = new Point(x, y + 5);
            presetBox = Combo(x + field, y, 310);
            presetBox.Items.AddRange(Presets.Names);
            presetBox.Items.Add("Custom (see All settings)");
            presetBox.SelectedIndexChanged += delegate { PickPreset(); };
            Button all = Theme.Button("All settings...", false);
            all.Location = new Point(x + w - 160, y - 2); all.Size = new Size(160, 30);
            all.Click += delegate { OpenSettings(); };
            y += 34;
            Label displayLabel = Theme.Label("Display", Theme.Body, Theme.Text);
            displayLabel.Location = new Point(x, y + 5);
            displayBox = Combo(x + field, y, 310);
            Opt display = Array.Find(Settings.Options(card), delegate(Opt o) { return o.Key == "display"; });
            displayBox.Items.AddRange(display.Names);
            displayBox.Tag = display;
            displayBox.SelectedIndexChanged += delegate
            {
                if (filling || displayBox.SelectedIndex < 0) return;
                userChose = true;
                store.Set("display", display.Values[displayBox.SelectedIndex]);
                store.Save();
                RefreshView();
            };
            y += 38;
            summary = Theme.Label("", Theme.Small, Theme.Dim);
            summary.AutoSize = false; summary.Location = new Point(x, y); summary.Size = new Size(w, 20);
            y += 20;
            summaryWarn = Theme.Label("", Theme.Small, Theme.Accent);
            summaryWarn.AutoSize = false; summaryWarn.Location = new Point(x, y); summaryWarn.Size = new Size(w, 34);
            summaryWarn.AutoEllipsis = true;
            y += 40;
            Controls.AddRange(new Control[] { presetLabel, presetBox, all, displayLabel, displayBox, summary, summaryWarn });

            // Play and the rest.
            play = Theme.Button("Play", true);
            play.Font = Theme.PlayFont;
            play.Location = new Point(x, y); play.Size = new Size(230, 46);
            play.Click += delegate { Play(); };
            Button keys = Theme.Button("Controls...", false);
            keys.Location = new Point(x + 246, y + 6); keys.Width = 120;
            keys.Click += delegate { using (ControlsForm f = new ControlsForm(false)) f.ShowDialog(this); };
            Button logs = Theme.Button("Logs", false);
            logs.Location = new Point(x + 376, y + 6); logs.Width = 80;
            logs.Click += delegate { Directory.CreateDirectory(Store.LogDir); Process.Start("explorer.exe", "\"" + Store.LogDir + "\""); };
            Button readme = Theme.Button("Help", false);
            readme.Location = new Point(x + 466, y + 6); readme.Width = 80;
            readme.Click += delegate { OpenHelp(); };
            y += 56;
            status = Theme.Label("", Theme.Small, Theme.Accent);
            status.AutoSize = false; status.Location = new Point(x, y); status.Size = new Size(w, 36);
            y += 40;
            Controls.AddRange(new Control[] { play, keys, logs, readme, status });
            ClientSize = new Size(w + 2 * x, y + 6);
            AcceptButton = play;
            watch.Interval = 40;
            watch.Tick += delegate { Watch(); };
            Shown += delegate
            {
                if (!invalidStreamline) { FirstStart(); return; }
                status.Text = "--streamline needs the unpacked SDK folder or the folder containing sl.interposer.dll.";
                if (playAtOnce) { Console.Error.WriteLine(status.Text); Environment.ExitCode = 1; Close(); }
            };
            FormClosing += delegate(object sender, FormClosingEventArgs e)
            {
                store.Save();
                if (game != null && !quitting) { e.Cancel = true; Hide(); }
            };
            RefreshView();
        }

        static ComboBox Combo(int x, int y, int width)
        {
            ComboBox c = new ComboBox();
            c.DropDownStyle = ComboBoxStyle.DropDownList;
            c.FlatStyle = FlatStyle.Flat;
            c.BackColor = Theme.Panel; c.ForeColor = Theme.Text; c.Font = Theme.Body;
            c.Location = new Point(x, y); c.Width = width;
            return c;
        }

        // ---- what the window shows ----

        void RefreshView()
        {
            filling = true;
            string exe = store.Get("game_exe", "");
            bool haveGame = exe.Length > 0 && File.Exists(exe);
            gameBox.Text = haveGame ? Path.GetDirectoryName(exe) : "(not chosen)";
            gameNote.Text = haveGame ? "\u2713 Runs " + Path.GetFileName(exe) + "." : "Choose the folder of your copy of the game (the folder with its .exe).";
            gameNote.ForeColor = haveGame ? Theme.Good : Theme.Accent;
            ShowProfileRow();
            string preset = Presets.Current(store, card);
            int at = Array.IndexOf(Presets.Keys, preset);
            presetBox.SelectedIndex = at < 0 ? Presets.Keys.Length : at;
            Opt display = (Opt)displayBox.Tag;
            displayBox.SelectedIndex = Math.Max(0, Array.IndexOf(display.Values, store.Get("display", display.Otherwise)));
            summary.Text = Summary();
            // (Before a game is chosen the profile is not known: nothing to warn of yet.)
            summaryWarn.Text = haveGame && Settings.Profile.State != "unknown" ? Grouped(Settings.NotApplied(store, card)) : "";
            int next = !haveGame ? 0 : !Settings.Profile.Loaded ? 1 : 2;
            for (int i = 0; i < steps.Length; i++) steps[i].ForeColor = i == next ? Theme.Accent : Theme.Text;
            play.Enabled = !checking;
            filling = false;
        }

        void ShowProfileRow()
        {
            ProfileStatus p = Settings.Profile;
            loadProfile.Text = foundProfile != null ? "Install found profile" : p.Loaded ? "Load another..." : "Load title profile...";
            if (checking)
            {
                profileState.Text = "Checking...";
                profileState.ForeColor = Theme.Dim;
                return;
            }
            if (p.Loaded)
            {
                profileState.Text = "\u2713 Loaded" + (p.ExeDiffers ? ", for another copy of the game's .exe" : "");
                profileState.ForeColor = p.ExeDiffers ? Theme.Accent : Theme.Good;
                // What is wrong first; where it came from last (a long folder is cut, all of it in the tooltip).
                List<string> notes = new List<string>();
                if (p.ExeDiffers) notes.Add("Made for another copy of the game's .exe: its 1440p, DLSS/FSR and frame-rate patches are off; its shader fixes are used.");
                if (p.Tables.StartsWith("missing:"))
                {
                    List<string> missing = new List<string>(p.Tables.Substring(8).Split(','));
                    // The pipeline list is optional: without it the first start prepares less ahead.
                    if (missing.Remove("pipelines"))
                        notes.Add("No pipeline list (pipelines.bin missing or damaged): the first start prepares fewer pipelines ahead, so it stutters more at first. Unpack the profile's archive again and press \"Load title profile...\".");
                    if (missing.Count > 0) notes.Add("Its table file " + string.Join(",", missing) + " is missing: put it beside the profile.");
                }
                if (p.Bcpack == "missing") notes.Add("No bcpack-tables.bin: BCPack textures show flat grey. Put it beside the profile.");
                if (p.Output && !p.Canvas && store.Get("resolution", "1440") == "1440")
                    notes.Add("An older profile: at 1440p it draws the HUD and menus larger than the console does. The profile handed out with this version keeps their size.");
                if (p.Others.Length > 0) notes.Add(p.Others.Length + " other cop" + (p.Others.Length == 1 ? "y was" : "ies were") + " found and not used: " + string.Join("; ", p.Others) + ".");
                bool trouble = notes.Count > 0;
                notes.Add("From " + p.Folder + ".");
                profileNote.Text = string.Join(" ", notes.ToArray());
                profileNote.ForeColor = trouble ? Theme.Accent : Theme.Dim;
                return;
            }
            profileNote.ForeColor = Theme.Dim;
            if (p.State == "refused")
            {
                profileState.Text = "\u2717 Not used: " + p.Why;
                profileState.ForeColor = Theme.Accent;
                profileNote.Text = "File: " + p.File + ". Load a working copy of profile.toml.";
            }
            else if (p.State == "error")
            {
                profileState.Text = "? Could not be checked";
                profileState.ForeColor = Theme.Accent;
                profileNote.Text = p.Why;
            }
            else if (p.State == "unknown" || store.Get("game_exe", "").Length == 0)
            {
                profileState.Text = "Not checked yet";
                profileState.ForeColor = Theme.Dim;
                profileNote.Text = "Choose the game folder first.";
            }
            else
            {
                profileState.Text = "\u2717 Not loaded";
                profileState.ForeColor = Theme.Accent;
                profileNote.Text = foundProfile != null
                    ? "Found " + foundProfile + ": press \"Install found profile\"."
                    : "Without it: no 1440p, DLSS, FSR, frame generation or 40/60 fps; BCPack textures show flat grey; lit places flood with white glare. Put profile.toml and bcpack-tables.bin beside foxhound-Kestrel.exe, or press Load." +
                      (p.Bcpack == "ok" ? " (A BCPack table file was found: textures are unpacked.)" : "");
            }
        }

        // The choices that do not apply, by reason ("1440p output, DLSS Balanced and 60 fps: needs the title
        // profile."): NotApplied's "<choice>: <reason> (<what instead>)" without the part in brackets.
        static string Grouped(List<string> lost)
        {
            if (lost.Count == 0) return "";
            List<string> reasons = new List<string>();
            Dictionary<string, List<string>> names = new Dictionary<string, List<string>>();
            foreach (string item in lost)
            {
                int colon = item.IndexOf(": ", StringComparison.Ordinal);
                string name = colon > 0 ? item.Substring(0, colon) : item;
                string why = colon > 0 ? Settings.Short(item.Substring(colon + 2)) : "";
                if (!names.ContainsKey(why)) { names[why] = new List<string>(); reasons.Add(why); }
                names[why].Add(name);
            }
            List<string> parts = new List<string>();
            foreach (string why in reasons)
            {
                List<string> n = names[why];
                string list = n.Count == 1 ? n[0] : string.Join(", ", n.GetRange(0, n.Count - 1).ToArray()) + " and " + n[n.Count - 1];
                parts.Add(why.Length > 0 ? list + ": " + why : list);
            }
            return "Not applied now: " + string.Join("; ", parts.ToArray()) + ".";
        }

        // One line of what the next run is: output, upscaler, frame generation, frame rate.
        string Summary()
        {
            Opt[] options = Settings.Options(card);
            Func<string, string> name = delegate(string key)
            {
                Opt o = Array.Find(options, delegate(Opt x) { return x.Key == key; });
                return Settings.Short(o.NameOf(store.Get(key, o.Otherwise)));
            };
            ProfileStatus p = Settings.Profile;
            string res = store.Get("resolution", "1440");
            string output = res == "1080" ? "Series S profile (1080p class)"
                : (res == "1440" || res == "3440") && !p.Output ? "Series X profile at the game's own 4K output"
                : res == "1440" ? "Series X profile, 1440p" : res == "3440" ? "Series X profile, 3440x1440" : "Series X profile, 4K";
            string up = Settings.DlssOn(store, card) ? "DLSS " + name("dlss") : Settings.FsrOn(store, card) ? "FSR " + name("fsr_mode") : "no upscaler";
            string fg = store.Get("framegen", "0");
            string frames = fg == "0" || Settings.ValueWhy(store, card, "framegen", fg) != null ? "no frame generation"
                : fg == "lossless" ? "set up for Lossless Scaling" : "frame generation " + name("framegen");
            string fps = p.FrameRate ? name("fps") : "30 fps";
            const string dot = "  \u00B7  ";
            return output + dot + up + dot + frames + dot + fps;
        }

        void PickPreset()
        {
            if (filling || presetBox.SelectedIndex < 0) return;
            if (presetBox.SelectedIndex >= Presets.Keys.Length) { OpenSettings(); return; }
            userChose = true;
            string preset = Presets.Keys[presetBox.SelectedIndex];
            List<string> changed = Presets.Apply(preset, store, card);
            status.Text = Presets.Names[presetBox.SelectedIndex] + ": " + Presets.Texts[presetBox.SelectedIndex] +
                (changed.Count > 0 ? " Changed: " + string.Join(", ", changed.ToArray()) + "." : "");
            RefreshView();
        }

        void OpenSettings()
        {
            string extraBefore = store.Get("extra", "");
            using (SettingsForm f = new SettingsForm(this, store, card))
            {
                f.Changed += delegate { userChose = true; RefreshView(); };
                f.ShowDialog(this);
            }
            RefreshView();
            // Further switches may name another profile folder or table file: asked again.
            if (store.Get("extra", "") != extraBefore) CheckProfile(null);
        }

        void OpenHelp()
        {
            foreach (string name in new string[] { "MANUAL.txt", "README.txt" })
            {
                string path = Path.Combine(here, name);
                if (!File.Exists(path)) continue;
                try { Process.Start(path); return; }
                catch (Exception) { }
            }
            MessageBox.Show(this, ProfileHelpText, "foxhound-Kestrel", MessageBoxButtons.OK, MessageBoxIcon.Information);
        }

        // ---- the title profile ----

        // Asks victory.exe about the title profile for the chosen game, shows it, then runs `then` (on this thread).
        // victory.exe hashes the game's executable (100 MB and more): asked on a thread of its own. Asked again at every
        // Play, so files placed while this window is open count.
        void CheckProfile(Action then)
        {
            string exe = store.Get("game_exe", "");
            if (exe.Length == 0 || !File.Exists(exe) || !File.Exists(Victory))
            {
                Settings.Profile = new ProfileStatus();
                RefreshView();
                if (then != null) then();
                return;
            }
            checking = true;
            RefreshView();
            string victory = Victory, declined = store.Get("profile_declined", "");
            Dictionary<string, string> env = Settings.ProfileEnvironment(store, here);
            ThreadPool.QueueUserWorkItem(delegate
            {
                ProfileStatus p = ProfileStatus.Parse(AskVictory(victory, "title-profile status \"" + exe + "\"", env));
                string found = p.Loaded ? null : FindProfileElsewhere(declined);
                Ui(delegate
                {
                    checking = false;
                    Settings.Profile = p;
                    foundProfile = found;
                    RefreshView();
                    if (then != null) then();
                });
            });
        }

        // A title profile the player downloaded and did not put in place: the newest profile*.toml in Downloads or on
        // the Desktop, or one folder down; null: none, or only the one they said no to.
        static string FindProfileElsewhere(string declined)
        {
            string home = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
            string best = null;
            DateTime newest = DateTime.MinValue;
            foreach (string root in new string[] { Path.Combine(home, "Downloads"), Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory) })
            {
                List<string> dirs = new List<string>();
                try
                {
                    if (!Directory.Exists(root)) continue;
                    dirs.Add(root);
                    dirs.AddRange(Directory.GetDirectories(root));
                }
                catch (IOException) { }
                catch (UnauthorizedAccessException) { }
                foreach (string dir in dirs)
                {
                    try
                    {
                        foreach (string f in Directory.GetFiles(dir, "profile*.toml"))
                        {
                            DateTime t = File.GetLastWriteTimeUtc(f);
                            if (t > newest && !string.Equals(f, declined, StringComparison.OrdinalIgnoreCase)) { newest = t; best = f; }
                        }
                    }
                    catch (IOException) { }
                    catch (UnauthorizedAccessException) { }
                }
            }
            return best;
        }

        void OfferFoundProfile()
        {
            string file = foundProfile;
            if (file == null) return;
            if (MessageBox.Show(this, "A title profile was found:\n" + file + "\n\nInstall it for this game? It is checked against the game, then copied with its table file (bcpack-tables.bin beside it) to Foxhound's own folder.",
                    "foxhound-Kestrel", MessageBoxButtons.YesNo, MessageBoxIcon.Question) == DialogResult.Yes)
                Install(file);
            else
            {
                store.Set("profile_declined", file);
                store.Save();
                foundProfile = null;
                RefreshView();
            }
        }

        // Lets the player choose a profile.toml (its table file beside it; choosing the .bin takes the profile.toml
        // beside it); victory.exe checks it against the game and copies both to %LOCALAPPDATA%\foxhound-kestrel\profiles.
        void LoadProfile()
        {
            string exe = store.Get("game_exe", "");
            if (exe.Length == 0 || !File.Exists(exe)) { status.Text = "Choose the game folder first."; return; }
            using (OpenFileDialog d = new OpenFileDialog())
            {
                d.Title = "Title profile: profile.toml (keep bcpack-tables.bin beside it)";
                d.Filter = "Title profile (profile*.toml)|profile*.toml|All TOML files (*.toml)|*.toml|Its table file (*.bin)|*.bin";
                string downloads = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), "Downloads");
                if (Directory.Exists(downloads)) d.InitialDirectory = downloads;
                if (d.ShowDialog(this) != DialogResult.OK) return;
                Install(d.FileName);
            }
        }

        void Install(string file)
        {
            string exe = store.Get("game_exe", "");
            if (exe.Length == 0 || !File.Exists(exe)) { status.Text = "Choose the game folder first."; return; }
            if (checking) return;
            bool was = Settings.Profile.Loaded;
            string victory = Victory;
            Dictionary<string, string> env = Settings.ProfileEnvironment(store, here);
            checking = true;
            status.Text = "Installing the title profile...";
            RefreshView();
            ThreadPool.QueueUserWorkItem(delegate
            {
                ProfileStatus p = ProfileStatus.Parse(AskVictory(victory, "title-profile install \"" + file + "\" \"" + exe + "\"", env));
                Ui(delegate
                {
                    checking = false;
                    if (p.Loaded) { foundProfile = null; status.Text = "Title profile installed."; }
                    else status.Text = "The title profile was not installed: " + (p.Why.Length > 0 ? p.Why : "it is not found where it was copied") + ".";
                    // (The status check then says what a run will see.)
                    CheckProfile(delegate { if (!was && Settings.Profile.Loaded) AfterProfileLoaded(); });
                });
            });
        }

        void AfterProfileLoaded()
        {
            store.Set("recommended_for", "profile");
            store.Save();
            if (Recommended.Ask(this, store, card, true, "The title profile is loaded: 1440p, DLSS and the other choices that need it can be used now."))
                status.Text = "Title profile loaded; the recommended settings are set.";
            else status.Text = "Title profile loaded.";
            RefreshView();
        }

        // The "PROFILE ..." line victory.exe printed for `arguments` (title-profile status or install), or why there is
        // none. Its output is read as it comes, so a full pipe cannot hold it up, and a victory.exe that does not answer
        // within a minute is ended (0.8.3 read to the end first, so its time limit never fired).
        static string AskVictory(string victory, string arguments, Dictionary<string, string> env)
        {
            try
            {
                using (Process p = new Process())
                {
                    p.StartInfo = Info(victory, arguments, Path.GetDirectoryName(victory), env);
                    object gate = new object();
                    string tagged = null, error = null;
                    p.OutputDataReceived += delegate(object sender, DataReceivedEventArgs e)
                    {
                        if (e.Data == null) return;
                        lock (gate) { if (tagged == null && e.Data.StartsWith("PROFILE ", StringComparison.Ordinal)) tagged = e.Data.Trim(); }
                    };
                    p.ErrorDataReceived += delegate(object sender, DataReceivedEventArgs e)
                    {
                        if (e.Data == null) return;
                        lock (gate) { if (error == null && e.Data.TrimStart().StartsWith("Error", StringComparison.OrdinalIgnoreCase)) error = e.Data.Trim(); }
                    };
                    p.Start();
                    p.BeginOutputReadLine(); p.BeginErrorReadLine();
                    if (!p.WaitForExit(60000)) { EndProcess(p); return "victory.exe did not answer within a minute"; }
                    p.WaitForExit();
                    lock (gate) { return tagged ?? error ?? "victory.exe gave no answer (exit code " + p.ExitCode + ")"; }
                }
            }
            catch (Exception e) { return e.Message; }
        }

        // ---- the first start ----

        void FirstStart()
        {
            if (!File.Exists(Victory))
            {
                status.Text = "victory.exe is not beside this launcher. Keep the files of the release together.";
                return;
            }
            bool upgraded = store.Has("recommended_asked") && store.Get("settings_version", "") != SettingsVersion;
            // A 0.8.3 or older launcher.ini with DLSS off and no Streamline folder: taken as "off for want of the folder",
            // so giving the folder turns DLSS on, as after a first start.
            if (upgraded && store.Get("dlss", "balanced") == "off" && Settings.StreamlineDir(store).Length == 0) store.Set("dlss_off_no_folder", "1");
            playWhenReady = playAtOnce;
            string exe = store.Get("game_exe", "");
            if (exe.Length == 0 || !File.Exists(exe))
            {
                MessageBox.Show(this, Welcome, "foxhound-Kestrel", MessageBoxButtons.OK, MessageBoxIcon.Information);
                PickGame();
                return;   // (PickGame asks about the profile, settles the settings and goes on.)
            }
            if (store.Get("shortcut_made", "0") != "1")
            {
                if (MakeShortcut(here)) status.Text = "A shortcut to this launcher was put on the desktop.";
                store.Set("shortcut_made", "1");
            }
            store.Save();
            CheckProfile(delegate { Settle(upgraded); Ready(); });
        }

        // Once the profile is known: the settings for this PC at the first start with a game (set without asking when
        // nothing of the player's is there to keep), offered once after an update and once when a profile came. The
        // questions wait for a start with the window (not --play).
        void Settle(bool upgraded)
        {
            if (!File.Exists(store.Get("game_exe", ""))) { RefreshView(); return; }
            string lead = null;
            if (store.Get("recommended_asked", "0") != "1")
            {
                if (!hadChoices && !userChose)
                {
                    Presets.Apply("recommended", store, card);
                    status.Text = "Settings were chosen for this PC (Recommended). The preset and \"All settings\" change them.";
                }
                else lead = "These are the recommended settings for this PC; your settings stay unless you agree.";
            }
            else if (upgraded) lead = "foxhound-Kestrel was updated. These are the recommended settings for this PC now; your settings stay unless you agree.";
            else if (store.Get("recommended_for", "") == "no-profile" && Settings.Profile.Loaded)
                lead = "The title profile is loaded now: 1440p, DLSS and the other choices that need it can be used.";
            if (lead != null)
            {
                if (playAtOnce) { RefreshView(); return; }
                if (Recommended.Ask(this, store, card, true, lead)) status.Text = "The recommended settings are set.";
            }
            store.Set("recommended_asked", "1");
            store.Set("recommended_for", Settings.Profile.Loaded ? "profile" : "no-profile");
            store.Set("settings_version", SettingsVersion);
            store.Save();
            RefreshView();
        }

        // After the first profile check with a game: a profile found elsewhere is offered, and --play starts.
        void Ready()
        {
            if (!playAtOnce && foundProfile != null) OfferFoundProfile();
            if (playWhenReady && File.Exists(store.Get("game_exe", ""))) { playWhenReady = false; Play(); }
        }

        void PickGame()
        {
            while (true)
            {
                string now = store.Get("game_exe", "");
                string chosen = FolderForm.Ask(this, "The folder of your copy of the game (the folder with its .exe).", now.Length > 0 ? Path.GetDirectoryName(now) : "", false);
                if (chosen == null) { RefreshView(); return; }
                // (The path of the .exe itself is taken too.)
                string exe = File.Exists(chosen) ? Path.GetFullPath(chosen) : Directory.Exists(chosen) ? Settings.FindExecutable(chosen) : null;
                if (exe != null)
                {
                    store.Set("game_exe", exe);
                    if (store.Get("shortcut_made", "0") != "1")
                    {
                        if (MakeShortcut(here)) status.Text = "A shortcut to this launcher was put on the desktop.";
                        store.Set("shortcut_made", "1");
                    }
                    store.Save();
                    CheckProfile(delegate { Settle(false); Ready(); });
                    return;
                }
                if (MessageBox.Show(this, "No executable was found in\n" + chosen + "\n(nor one folder below). Choose another folder?", "foxhound-Kestrel", MessageBoxButtons.RetryCancel, MessageBoxIcon.Warning) != DialogResult.Retry) { RefreshView(); return; }
            }
        }

        void FindStreamline()
        {
            foreach (string guess in new string[] { Environment.GetEnvironmentVariable("VICTORY_STREAMLINE_DIR"), Path.Combine(here, "streamline") })
            {
                if (string.IsNullOrEmpty(guess) || !Directory.Exists(guess)) continue;
                string found = Settings.InterposerFolder(guess, 3);
                if (found != null) { store.Set("streamline_dir", found); return; }
            }
            // Off because no Streamline folder is known: marked, so that giving the folder later turns DLSS on, while
            // a player's own "off" stays off.
            if (!store.Has("dlss")) { store.Set("dlss", "off"); store.Set("dlss_off_no_folder", "1"); }
        }

        // A FidelityFX folder found without asking: the one given to the layer, or "fidelityfx" beside foxhound-Kestrel.
        void FindFidelityFx()
        {
            foreach (string guess in new string[] { Environment.GetEnvironmentVariable("VICTORY_FIDELITYFX_DIR"), Path.Combine(here, "fidelityfx") })
            {
                if (string.IsNullOrEmpty(guess) || !Directory.Exists(guess)) continue;
                string found = Settings.FfxFolder(guess, 4);
                if (found != null && Settings.FfxProblem(found) == null) { store.Set("fidelityfx_dir", found); store.Save(); return; }
            }
        }

        internal static bool MakeShortcut(string here)
        {
            try
            {
                string path = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory), "foxhound-Kestrel.lnk");
                IShellLinkW link = (IShellLinkW)new ShellLinkObject();
                link.SetPath(Application.ExecutablePath);
                link.SetWorkingDirectory(here);
                link.SetDescription("foxhound-Kestrel launcher");
                ((System.Runtime.InteropServices.ComTypes.IPersistFile)link).Save(path, false);
                return true;
            }
            catch (Exception) { return false; }
        }

        // ---- preparing and starting ----

        void Play()
        {
            if (game != null || loading != null || checking) return;
            store.Save();
            if (!File.Exists(Victory)) { status.Text = "victory.exe is not beside this launcher."; return; }
            string exe = store.Get("game_exe", "");
            if (exe.Length == 0 || !File.Exists(exe)) { PickGame(); return; }
            status.Text = "Checking the title profile...";
            CheckProfile(delegate { PlayChecked(exe); });
        }

        void PlayChecked(string exe)
        {
            if (game != null || loading != null) return;
            status.Text = "";
            // Choices that will not apply are said before the start (0.8.3 dropped them silently): load the profile,
            // play without them, or go back. Not asked again while they and the profile stay the same, if so ticked.
            List<string> lost = Settings.NotApplied(store, card);
            if (lost.Count > 0 && !prepareOnly)
            {
                ProfileStatus p = Settings.Profile;
                string sig = p.State + (p.ExeDiffers ? " other-exe" : "") + "|" + string.Join("|", lost.ToArray());
                if (store.Get("not_applied_ok", "") != sig)
                {
                    bool profileWhy = !p.Loaded || p.ExeDiffers;
                    string text = "These choices do not apply now:\n\n- " + string.Join("\n- ", lost.ToArray()) + "\n\n" +
                        (!p.Loaded ? "Without the title profile, textures packed with BCPack also show flat grey, lit rooms and places flood with white glare (the light estimate needs the profile), and some known shader faults are not fixed.\n\n"
                            : p.ExeDiffers ? "The title profile was made for another copy of the game's .exe (changed, or another version): its patches are off.\n\n" : "") +
                        "Your choices are kept and apply once their need is met.";
                    string[] buttons = profileWhy ? new string[] { "Load title profile...", "Play without them", "Cancel" } : new string[] { "Play without them", "Cancel" };
                    bool dontAsk;
                    int pick = ChoiceForm.Ask(this, "foxhound-Kestrel", text, buttons, "Don't ask again while this stays the same", out dontAsk);
                    string choice = pick < 0 ? "Cancel" : buttons[pick];
                    if (choice == "Cancel") return;
                    if (choice == "Load title profile...") { LoadProfile(); return; }
                    if (dontAsk) { store.Set("not_applied_ok", sig); store.Save(); }
                }
            }
            string cpu = CpuCheck.Warning();
            if (cpu != null && !prepareOnly && store.Get("cpu_ok", "") != "1")
            {
                if (MessageBox.Show(this, cpu, "foxhound-Kestrel", MessageBoxButtons.YesNo, MessageBoxIcon.Warning, MessageBoxDefaultButton.Button2) != DialogResult.Yes) return;
                store.Set("cpu_ok", "1");
                store.Save();
            }
            string memory = MemoryCheck.Warning();
            if (memory != null && !prepareOnly && MessageBox.Show(this, memory, "foxhound-Kestrel", MessageBoxButtons.YesNo, MessageBoxIcon.Warning, MessageBoxDefaultButton.Button2) != DialogResult.Yes) return;
            string away = D3d12Check.Away(here);
            if (away != null) { MessageBox.Show(this, away, "foxhound-Kestrel", MessageBoxButtons.OK, MessageBoxIcon.Warning); status.Text = "victory.exe is not beside foxhound-Kestrel.exe."; return; }
            bool fetchD3d12 = D3d12Check.Missing(here, store);
            if (fetchD3d12 && MessageBox.Show(this, D3d12Check.Question, "foxhound-Kestrel", MessageBoxButtons.YesNo, MessageBoxIcon.Question) != DialogResult.Yes)
            {
                status.Text = "On Windows 10 the game needs Microsoft's Direct3D 12 runtime beside victory.exe.";
                return;
            }
            Dictionary<string, string> env = Settings.Environment_(store, card, here);
            env["VICTORY_GAME_DIR"] = Path.GetDirectoryName(exe);
            string console = Settings.SeriesS(store) ? "series-s" : "series-x";
            cancelled = false;
            loading = new LoadingForm();
            loading.Skipped += delegate { EndProcess(tool); };
            loading.Cancelled += delegate { cancelled = true; EndProcess(tool); EndProcess(game); };
            loading.Show();
            Hide();
            string victory = Victory;
            ProfileStatus profile = Settings.Profile;
            Thread t = new Thread(delegate() { Prepare(victory, exe, console, env, fetchD3d12, profile); });
            t.IsBackground = true;
            t.Start();
        }

        void Ui(Action a)
        {
            try { if (IsHandleCreated) BeginInvoke(a); }
            catch (InvalidOperationException) { }
        }

        void Stage(string stage, string detail, int done, int total)
        {
            Ui(delegate { if (loading != null) loading.Show_(stage, detail, done, total); });
        }

        // An unattended preparation has no launcher window to return to on failure.
        void PrepareFailed(string message, int code)
        {
            Ui(delegate
            {
                if (prepareOnly) { Environment.ExitCode = code; Application.Exit(); }
                else BackToLauncher(message);
            });
        }

        // The title profile's part of the shader stage's stamp: its file's contents decide translations (its roles).
        static string ProfileStamp(ProfileStatus p)
        {
            if (!p.Loaded || !File.Exists(p.File)) return "no-profile";
            try
            {
                using (System.Security.Cryptography.SHA256 sha = System.Security.Cryptography.SHA256.Create())
                    return "profile " + BitConverter.ToString(sha.ComputeHash(File.ReadAllBytes(p.File))).Replace("-", "");
            }
            catch (Exception) { return "profile " + p.File + " " + File.GetLastWriteTimeUtc(p.File).Ticks; }
        }

        // (Worker thread.) Shaders, pipelines, then the title.
        void Prepare(string victory, string exe, string console, Dictionary<string, string> env, bool fetchD3d12, ProfileStatus profile)
        {
            try
            {
                Directory.CreateDirectory(Store.LogDir);
                if (fetchD3d12)
                {
                    Stage("Fetching Microsoft's Direct3D 12 runtime", "Windows 10 needs it: about 20 MB from nuget.org, once.", -1, 0);
                    int got = RunTool("get-d3d12", env, Path.Combine(Store.LogDir, "get-d3d12.log"), delegate(string line) { });
                    if (cancelled) { PrepareFailed("Cancelled.", 1); return; }
                    if (got != 0 || D3d12Check.Missing(here, null)) { PrepareFailed("Microsoft's Direct3D 12 runtime could not be fetched (see get-d3d12.log under Logs).", got == 0 ? 1 : got); return; }
                }
                Dictionary<string, string> toolEnv = new Dictionary<string, string>(env, StringComparer.OrdinalIgnoreCase);
                // The tools cannot ask the card as a run does: NVIDIA and Intel cards run waves of
                // 32 lanes, AMD cards the console's 64.
                if (!card.Amd) toolEnv["VICTORY_HOST_WAVE"] = "32";
                // The shader tools load the same title profile as the run, from this executable.
                toolEnv["VICTORY_TITLE_EXE"] = exe;
                FileInfo layer = new FileInfo(victory);
                List<string> parts = new List<string>();
                foreach (KeyValuePair<string, string> p in toolEnv)
                    if (Array.IndexOf(Settings.NotOfShaders, p.Key.ToUpperInvariant()) < 0) parts.Add(p.Key + "=" + p.Value);
                parts.Sort(StringComparer.Ordinal);
                // The title profile decides translations too (its key is in the shader cache's): loading one
                // or another makes the shaders translate ahead again.
                string stamp = layer.Length + " " + layer.LastWriteTimeUtc.Ticks + " " + Path.GetDirectoryName(exe) + " " + ProfileStamp(profile) + " " + string.Join(" ", parts.ToArray());
                string stampFile = Path.Combine(Store.Dir, "prepared.txt");
                string before = File.Exists(stampFile) ? File.ReadAllText(stampFile) : "";
                string prepLog = Path.Combine(Store.LogDir, "prepare.log");
                File.WriteAllText(prepLog, "");
                DateTime began = DateTime.Now;
                if (before != stamp)
                {
                    int total = 0;
                    int.TryParse(store.Get("shader_total", "0"), out total);
                    // The supported build has 25,758 (before a first pass has counted them here).
                    if (total == 0) total = 25758;
                    int last = 0;
                    Stage("Translating the game's shaders", "Once per version of foxhound-Kestrel, title profile and set of switches: a few minutes.", -1, 0);
                    int code = RunTool("shaders \"" + Path.GetDirectoryName(exe) + "\"", toolEnv, prepLog, delegate(string line)
                    {
                        Match m = Regex.Match(line, @"^(\d+) shaders in the cache");
                        if (!m.Success) return;
                        last = int.Parse(m.Groups[1].Value);
                        Stage("Translating the game's shaders", string.Format("{0:N0} shaders done, {1:0} s. Once per version of foxhound-Kestrel, title profile and set of switches.", last, (DateTime.Now - began).TotalSeconds), last, total);
                    });
                    if (cancelled) { PrepareFailed("Cancelled.", 1); return; }
                    if (code != 0) { PrepareFailed("The shaders could not be translated (see prepare.log under Logs). Is the game folder right?", code); return; }
                    File.WriteAllText(stampFile, stamp);
                    if (last > 0) { int t = last; Ui(delegate { store.Set("shader_total", t.ToString()); store.Save(); }); }
                }
                began = DateTime.Now;
                Stage("Compiling pipelines", "Seconds when they were compiled before; the first time, and after an update of foxhound-Kestrel or of the graphics driver, much longer.", -1, 0);
                int known = -1;
                Ui(delegate { if (loading != null) loading.CanSkip(true); });
                // (A title profile that lists the game's pipelines has them added to the record first: a first
                // start then compiles them all here.)
                int warmCode = RunTool("warm", toolEnv, prepLog, delegate(string line)
                {
                    Match k = Regex.Match(line, @"^(\d+) pipelines known");
                    if (k.Success) known = int.Parse(k.Groups[1].Value);
                    Match m = Regex.Match(line, @"^(\d+) of (\d+), ");
                    if (!m.Success) return;
                    int done = int.Parse(m.Groups[1].Value), all = int.Parse(m.Groups[2].Value);
                    double spent = (DateTime.Now - began).TotalSeconds;
                    double left = done > 0 ? spent * (all - done) / done : 0;
                    string rest = left >= 90 ? string.Format("about {0:0} minutes left", left / 60) : string.Format("about {0:0} s left", left);
                    string slow = left >= 600 ? " The graphics driver is compiling them anew (the first time, or after an update), those the game draws first first. \"Skip\" starts the game now: the rest are compiled while you play, and until then some things it draws are missing and the frame rate is lower." : "";
                    Stage("Compiling pipelines", string.Format("{0:N0} of {1:N0}, {2}.", done, all, rest) + slow, done, all);
                });
                Ui(delegate { if (loading != null) loading.CanSkip(false); });
                if (cancelled) { PrepareFailed("Cancelled.", 1); return; }
                if (prepareOnly)
                {
                    if (warmCode != 0) { PrepareFailed("Pipeline preparation did not finish (see prepare.log under Logs).", warmCode); return; }
                    Ui(delegate { if (loading != null) { loading.Close(); loading = null; } Application.Exit(); });
                    return;
                }
                // (A pipeline not made yet is waited for up to half a second a frame; past that what it draws is left out
                // until it is made: pipeline/make.rs.)
                Stage("Starting the game", known == 0
                    ? "First run on this PC: each scene compiles its pipelines the first time it is shown. Until they are made, some objects and effects are missing and the frame rate is low (the frame-rate counter says how many are being made). This is remembered: the next start compiles them here, ahead. (A title profile that lists the game's pipelines has them compiled ahead of the first start.) F1 while playing: settings."
                    : "The window appears in about half a minute. F1 while playing: settings, restart, quit.", -1, 0);
                Ui(delegate { Start(victory, exe, console, env, profile); });
            }
            catch (Exception e)
            {
                PrepareFailed("Could not prepare: " + e.Message, 1);
            }
        }

        static ProcessStartInfo Info(string exe, string arguments, string folder, Dictionary<string, string> env)
        {
            ProcessStartInfo i = new ProcessStartInfo(exe, arguments);
            i.UseShellExecute = false; i.CreateNoWindow = true;
            i.RedirectStandardOutput = true; i.RedirectStandardError = true;
            i.StandardOutputEncoding = Encoding.UTF8; i.StandardErrorEncoding = Encoding.UTF8;
            i.WorkingDirectory = folder;
            // Switches left over in this session do not reach the run (those it hands on are in `env`).
            List<string> old = new List<string>();
            foreach (System.Collections.DictionaryEntry e in i.EnvironmentVariables)
                if (e.Key.ToString().StartsWith("VICTORY_", StringComparison.OrdinalIgnoreCase)) old.Add(e.Key.ToString());
            foreach (string k in old) i.EnvironmentVariables.Remove(k);
            foreach (KeyValuePair<string, string> p in env) i.EnvironmentVariables[p.Key] = p.Value;
            return i;
        }

        internal int RunTool(string arguments, Dictionary<string, string> env, string logFile, Action<string> line)
        {
            object gate = new object();
            using (StreamWriter w = new StreamWriter(logFile, true, new UTF8Encoding(false)))
            using (Process p = new Process())
            {
                w.AutoFlush = true;
                p.StartInfo = Info(Victory, arguments, here, env);
                DataReceivedEventHandler on = delegate(object sender, DataReceivedEventArgs e)
                {
                    if (e.Data == null) return;
                    lock (gate) { w.WriteLine(e.Data); }
                    line(e.Data);
                };
                p.OutputDataReceived += on;
                p.ErrorDataReceived += on;
                lock (gate) { w.WriteLine("> victory.exe " + arguments); }
                p.Start();
                tool = p;
                p.BeginOutputReadLine(); p.BeginErrorReadLine();
                p.WaitForExit();
                tool = null;
                int code = p.ExitCode;
                if (code != 0) w.WriteLine("victory.exe exited with code " + code);
                return code;
            }
        }

        // Ends a tool or the game. The processes `victory warm` starts end by themselves at their
        // next line once the one that started them is gone.
        static void EndProcess(Process p)
        {
            if (p == null) return;
            try
            {
                if (p.HasExited) return;
                p.Kill();
                p.WaitForExit(5000);
            }
            catch (Exception) { }
        }

        void Start(string victory, string exe, string console, Dictionary<string, string> env, ProfileStatus profile)
        {
            if (cancelled) { BackToLauncher("Cancelled."); return; }
            try
            {
                // The last 8 logs are kept.
                string[] old = Directory.GetFiles(Store.LogDir, "kestrel-*.log");
                Array.Sort(old, StringComparer.Ordinal);
                for (int n = 0; n < old.Length - 7; n++) { try { File.Delete(old[n]); } catch (IOException) { } }
                // A capture trigger left by an earlier run (the layer watches the file and does not remove it) would
                // capture this run's first frame, and a run takes one capture: F2 then did nothing (2026-11-29).
                try { File.Delete(Path.Combine(Settings.CaptureDir, "go")); } catch (IOException) { } catch (UnauthorizedAccessException) { }
                logPath = Path.Combine(Store.LogDir, "kestrel-" + DateTime.Now.ToString("yyyyMMdd-HHmmss") + ".log");
                log = new StreamWriter(logPath, false, new UTF8Encoding(false));
                log.AutoFlush = true;
                List<string> parts = new List<string>();
                foreach (KeyValuePair<string, string> p in env) if (p.Key != "VICTORY_GAME_DIR") parts.Add(p.Key + "=" + p.Value);
                parts.Sort(StringComparer.Ordinal);
                // The header: what was chosen, the title profile, what of it is not passed and why, and the
                // switches passed, last (scripts read "switches: " to the line's end).
                List<string> lost = Settings.NotApplied(store, card);
                log.WriteLine("# launcher " + Application.ProductVersion + "; card: " + card.Name + string.Format(" {0:0.#} GB", card.Gb) + "; console=" + console +
                    "; display=" + store.Get("display", "fullscreen") + "; profile=" + profile.Summary() + "; chosen: " + Settings.Chosen(store, card) +
                    "; not passed: " + (lost.Count == 0 ? "none" : string.Join(" / ", lost.ToArray())) + "; switches: " + string.Join(" ", parts.ToArray()));
                Process p2 = new Process();
                p2.StartInfo = Info(victory, "run \"" + exe + "\" --console " + console + " --execute", here, env);
                StreamWriter w = log;
                DataReceivedEventHandler on = delegate(object sender, DataReceivedEventArgs e)
                {
                    if (e.Data == null) return;
                    if (e.Data.StartsWith("victory-key ", StringComparison.Ordinal))
                    {
                        string key = e.Data.Substring(12).Trim();
                        Ui(delegate { GameKey(key); });
                    }
                    lock (w) { try { w.WriteLine(e.Data); } catch (ObjectDisposedException) { } }
                };
                p2.OutputDataReceived += on;
                p2.ErrorDataReceived += on;
                p2.Start();
                p2.BeginOutputReadLine(); p2.BeginErrorReadLine();
                game = p2;
                SetPriority();
                window = IntPtr.Zero;
                watch.Start();
            }
            catch (Exception e)
            {
                BackToLauncher("The game could not be started: " + e.Message);
            }
        }

        void BackToLauncher(string text)
        {
            watch.Stop();
            if (loading != null) { loading.Close(); loading = null; }
            if (menu != null) { menu.Close(); menu = null; }
            if (game != null) { try { game.Dispose(); } catch (Exception) { } game = null; }
            if (log != null) { lock (log) { log.Dispose(); } log = null; }
            window = IntPtr.Zero;
            status.Text = text;
            RefreshView();
            Show();
            Activate();
        }

        // The last "Error: ..." line the game wrote, with a space in front; "" if none.
        string LastError()
        {
            try
            {
                // The game's output is read to its end first.
                if (game != null) game.WaitForExit();
                string found = "";
                using (FileStream f = new FileStream(logPath, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
                using (StreamReader r = new StreamReader(f))
                {
                    string line;
                    while ((line = r.ReadLine()) != null)
                        if (line.StartsWith("Error: ", StringComparison.Ordinal)) found = line.Substring(7);
                }
                return found.Length > 0 ? "\n\n" + found + "\n\n" : "";
            }
            catch (Exception) { return ""; }
        }

        // ---- while the title runs (every 40 ms) ----

        void Watch()
        {
            if (game == null) return;
            if (game.HasExited)
            {
                int code = 0;
                try { code = game.ExitCode; } catch (InvalidOperationException) { }
                if (quitting) { Application.Exit(); return; }
                BackToLauncher(window == IntPtr.Zero
                    ? "The game ended before its window appeared (code " + code + ")." + LastError() + " The rest is at the end of the newest log (Logs)."
                    : "The game ended (code " + code + "). Log: " + Path.GetFileName(logPath));
                return;
            }
            if (window == IntPtr.Zero)
            {
                game.Refresh();
                IntPtr h = game.MainWindowHandle;
                if (h == IntPtr.Zero) return;
                window = h;
                if (loading != null) { loading.Close(); loading = null; }
            }
        }

        // A key the game's window was given (its line "victory-key F1" on standard output).
        void GameKey(string key)
        {
            if (game == null) return;
            if (key == "F1")
            {
                if (menu != null && menu.Visible) CloseMenu();
                else OpenMenu();
            }
            // F2 (diagnostics build): the frame being drawn is saved.
            else if (key == "F2" && Settings.Diag(store))
            {
                try
                {
                    Directory.CreateDirectory(Settings.CaptureDir);
                    File.WriteAllText(Path.Combine(Settings.CaptureDir, "go"), "go");
                    File.AppendAllText(Path.Combine(Settings.CaptureDir, "notes.txt"), DateTime.Now.ToString("yyyy-MM-dd HH:mm:ss") + " F2, log " + Path.GetFileName(logPath) + "\r\n");
                }
                catch (IOException) { }
            }
        }

        void SetPriority()
        {
            if (game == null) return;
            try
            {
                string p = store.Get("priority", "normal");
                game.PriorityClass = p == "high" ? ProcessPriorityClass.High : p == "above" ? ProcessPriorityClass.AboveNormal : ProcessPriorityClass.Normal;
            }
            catch (Exception) { }
        }

        void OpenMenu()
        {
            if (menu == null)
            {
                menu = new MenuForm(store, card);
                menu.Back += CloseMenu;
                menu.Changed += delegate(Opt o)
                {
                    if (o.Key == "priority") SetPriority();
                };
                menu.Restart += delegate { RestartGame(); };
                menu.Quit += delegate { quitting = true; EndGame(); };
            }
            menu.Refill();
            PlaceMenu();
            menu.Show();
            menu.Activate();
        }

        void PlaceMenu()
        {
            Rectangle m = window != IntPtr.Zero ? Screen.FromHandle(window).Bounds : Screen.PrimaryScreen.Bounds;
            menu.Location = new Point(m.Left + (m.Width - menu.Width) / 2, m.Top + Math.Max(0, (m.Height - menu.Height) / 2));
        }

        void CloseMenu()
        {
            if (menu != null) menu.Hide();
            if (window != IntPtr.Zero) Native.SetForegroundWindow(window);
        }

        // Asks the window to close, then ends the process (the title has no way out of its own).
        void EndGame()
        {
            if (menu != null) menu.Hide();
            Process p = game;
            if (p == null) return;
            try
            {
                if (!p.HasExited) { p.CloseMainWindow(); if (!p.WaitForExit(2500)) EndProcess(p); p.WaitForExit(5000); }
            }
            catch (Exception) { }
        }

        void RestartGame()
        {
            EndGame();
            BackToLauncher("");
            Play();
        }
    }

    static class Program
    {
        [STAThread]
        static void Main(string[] args)
        {
            Native.SetProcessDPIAware();
            Application.EnableVisualStyles();
            Application.SetCompatibleTextRenderingDefault(false);
            bool first;
            using (Mutex one = new Mutex(true, "FoxhoundKestrelLauncher-7c1e", out first))
            {
                if (!first)
                {
                    MessageBox.Show("foxhound-Kestrel is running already (press F1 in the game for its settings).", "foxhound-Kestrel", MessageBoxButtons.OK, MessageBoxIcon.Information);
                    return;
                }
                // FSR upscaling did not start in the last game (the game leaves this note): the
                // advice once, then the note goes.
                string fsrNote = Path.Combine(Path.GetDirectoryName(Application.ExecutablePath), "fsr-could-not-start.txt");
                if (File.Exists(fsrNote))
                {
                    try { File.Delete(fsrNote); } catch (IOException) { } catch (UnauthorizedAccessException) { }
                    MessageBox.Show("FSR could not start on this driver in the last game; the picture was stretched from the lower internal size instead, so it looked softer.\n\nTurn FSR off here, or update the graphics driver.", "foxhound-Kestrel", MessageBoxButtons.OK, MessageBoxIcon.Warning);
                }
                Application.Run(new MainForm(args));
            }
        }
    }
}
