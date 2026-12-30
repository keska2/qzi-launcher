// QZI Launcher setup and uninstaller. One file, compiled with the C# compiler that is part of Windows.
//   (no arguments)      installer window
//   /S [/D=folder] [/M=folder]   silent install; /D is the launcher, /M the Minecraft files
//   /update <folder>    used by the launcher: waits for it to close, replaces it, starts it again
//   /uninstall [/S]     removes the program; profiles and worlds are kept
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.IO;
using System.Reflection;
using System.Threading;
using System.Web.Script.Serialization;
using System.Windows.Forms;
using Microsoft.Win32;

[assembly: AssemblyTitle("QZI Launcher Setup")]
[assembly: AssemblyProduct("QZI Launcher")]
[assembly: AssemblyCompany("QZI")]
[assembly: AssemblyVersion(Setup.Version + ".0")]
[assembly: AssemblyFileVersion(Setup.Version + ".0")]
[assembly: AssemblyInformationalVersion(Setup.Version)]

static partial class Setup
{
    const string App = "QZI Launcher";
    const string Exe = "QZI Launcher.exe";
    const string Uninstaller = "Uninstall.exe";
    const string Key = @"Software\Microsoft\Windows\CurrentVersion\Uninstall\QZIMinecraft";
    // Opened by the join page of the website, see src/discord.rs.
    const string LinkKey = @"Software\Classes\qzi-launcher";
    static readonly string[] Files = { Exe, "WebView2Loader.dll" };
    static readonly string Self = Assembly.GetExecutingAssembly().Location;
    static readonly string DesktopLink = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory), App + ".lnk");
    static readonly string MenuLink = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Programs), App + ".lnk");

    [STAThread]
    static int Main(string[] args)
    {
        Application.EnableVisualStyles();
        bool silent = Array.Exists(args, a => a.Equals("/S", StringComparison.OrdinalIgnoreCase));
        try
        {
            if (args.Length > 0 && args[0] == "/uninstall") return Uninstall(silent);
            if (args.Length > 1 && args[0] == "/update") return Update(args[1]);
            if (silent)
            {
                string dir = DefaultDir(), mc = DataDir();
                foreach (string a in args)
                {
                    if (a.StartsWith("/D=")) dir = Path.GetFullPath(a.Substring(3));
                    if (a.StartsWith("/M=")) mc = Path.GetFullPath(a.Substring(3));
                }
                PlaceMinecraft(mc);
                Install(dir, false, true);
                return 0;
            }
            Application.Run(new Window());
            return 0;
        }
        catch (Exception e)
        {
            if (silent) { Console.Error.WriteLine(e.Message); return 1; }
            MessageBox.Show(e.Message, App, MessageBoxButtons.OK, MessageBoxIcon.Error);
            return 1;
        }
    }

    static string Installed()
    {
        using (RegistryKey k = Registry.CurrentUser.OpenSubKey(Key)) return (k == null ? null : k.GetValue("InstallLocation") as string) ?? "";
    }

    static string DefaultDir()
    {
        string old = Installed();
        return old == "" ? Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Programs", App) : old;
    }

    static bool Same(string a, string b) { return string.Equals(Path.GetFullPath(a).TrimEnd('\\'), Path.GetFullPath(b).TrimEnd('\\'), StringComparison.OrdinalIgnoreCase); }

    // The same places as HOME and DATA in src/store.rs.
    static string Home() { return Environment.GetEnvironmentVariable("QZI_HOME") ?? Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), ".qzi-minecraft"); }

    static Dictionary<string, object> Settings()
    {
        string f = Path.Combine(Home(), "settings.json");
        return File.Exists(f) ? new JavaScriptSerializer().Deserialize<Dictionary<string, object>>(File.ReadAllText(f)) : new Dictionary<string, object>();
    }

    static string DataDir()
    {
        object d;
        try { return Settings().TryGetValue("dataDir", out d) && !string.IsNullOrEmpty(d as string) ? (string)d : Home(); }
        catch (ArgumentException) { return Home(); }
    }

    /// Chooses the folder for profiles, worlds and game files. Existing ones are copied; the old folder stays as it is.
    static void PlaceMinecraft(string to)
    {
        string from = DataDir();
        if (Same(from, to)) return;
        if (Process.GetProcessesByName("QZI Launcher").Length + Process.GetProcessesByName("QZI Minecraft").Length > 0) throw new Exception("QZI Launcher is running. Close it and try again.");
        if ((Path.GetFullPath(to) + "\\").StartsWith(Path.GetFullPath(from).TrimEnd('\\') + "\\", StringComparison.OrdinalIgnoreCase)) throw new Exception("The new Minecraft folder is inside the current one. Choose another folder.");
        bool used = Directory.Exists(to) && Directory.GetFileSystemEntries(to).Length > 0, have = Directory.Exists(Path.Combine(from, "profiles"));
        // Files of an earlier installation may be used again, for example after Windows was reinstalled.
        if (used && (have || !Directory.Exists(Path.Combine(to, "profiles")))) throw new Exception("The Minecraft folder is not empty. Choose an empty or new folder:\n" + to);
        Dictionary<string, object> s = Settings();
        Directory.CreateDirectory(to);
        if (have)
            foreach (string d in new[] { "profiles", "shared", "backups" })
            {
                if (!Directory.Exists(Path.Combine(from, d))) continue;
                // robocopy is part of Windows and copies paths that are too long for .NET. 8 and above mean failure.
                using (Process p = Process.Start(new ProcessStartInfo("robocopy.exe", "\"" + Path.Combine(from, d) + "\" \"" + Path.Combine(to, d) + "\" /E /XJ /R:2 /W:1 /MT:8 /NFL /NDL /NJH /NJS /NP") { CreateNoWindow = true, UseShellExecute = false }))
                {
                    p.WaitForExit();
                    if (p.ExitCode < 8) continue;
                }
                try { Directory.Delete(to, true); } catch (Exception) { }
                throw new Exception("The Minecraft files could not be copied. Check the free space and close programs that use them. Your files are still in\n" + from);
            }
        s["dataDir"] = to;
        string f = Path.Combine(Home(), "settings.json");
        Directory.CreateDirectory(Home());
        File.WriteAllText(f + ".new", new JavaScriptSerializer().Serialize(s));
        if (File.Exists(f)) File.Replace(f + ".new", f, f + ".bak"); else File.Move(f + ".new", f);
    }

    static List<Process> Running(string dir)
    {
        List<Process> found = new List<Process>();
        foreach (Process p in Process.GetProcessesByName(Path.GetFileNameWithoutExtension(Exe)))
        {
            try { if (string.Equals(p.MainModule.FileName, Path.Combine(dir, Exe), StringComparison.OrdinalIgnoreCase)) found.Add(p); }
            catch (Exception) { }
        }
        return found;
    }

    static void Install(string dir, bool desktop, bool menu)
    {
        string old = Installed();
        if (old != "" && (Same(old, dir) || !File.Exists(Path.Combine(old, Exe)))) old = "";
        if (Running(dir).Count + (old == "" ? 0 : Running(old).Count) > 0) throw new Exception("QZI Launcher is running. Close it and try again.");
        Directory.CreateDirectory(dir);
        long size = 0;
        // Everything is written next to the old files first, so an interrupted update leaves a working launcher.
        foreach (string f in Files)
            using (Stream s = Assembly.GetExecutingAssembly().GetManifestResourceStream(f))
            using (FileStream o = File.Create(Path.Combine(dir, f + ".new"))) { s.CopyTo(o); size += o.Length; }
        foreach (string f in Files)
        {
            string to = Path.Combine(dir, f);
            if (File.Exists(to)) File.Replace(to + ".new", to, null); else File.Move(to + ".new", to);
        }
        string un = Path.Combine(dir, Uninstaller);
        if (!string.Equals(Self, un, StringComparison.OrdinalIgnoreCase)) File.Copy(Self, un, true);
        size += new FileInfo(un).Length;
        bool moved = old != "";
        if (desktop || moved && Same(LinkTarget(DesktopLink, old), Path.Combine(old, Exe))) Link(DesktopLink, dir);
        if (menu || moved && Same(LinkTarget(MenuLink, old), Path.Combine(old, Exe))) Link(MenuLink, dir);
        using (RegistryKey k = Registry.CurrentUser.CreateSubKey(Key))
        {
            k.SetValue("DisplayName", App);
            k.SetValue("DisplayVersion", Version);
            k.SetValue("Publisher", "QZI");
            k.SetValue("DisplayIcon", Path.Combine(dir, Exe));
            k.SetValue("InstallLocation", dir);
            k.SetValue("UninstallString", "\"" + un + "\" /uninstall");
            k.SetValue("QuietUninstallString", "\"" + un + "\" /uninstall /S");
            k.SetValue("EstimatedSize", (int)(size / 1024), RegistryValueKind.DWord);
            k.SetValue("NoModify", 1, RegistryValueKind.DWord);
            k.SetValue("NoRepair", 1, RegistryValueKind.DWord);
        }
        using (RegistryKey k = Registry.CurrentUser.CreateSubKey(LinkKey))
        using (RegistryKey c = k.CreateSubKey(@"shell\open\command"))
        {
            k.SetValue("", "URL:" + App);
            k.SetValue("URL Protocol", "");
            c.SetValue("", "\"" + Path.Combine(dir, Exe) + "\" \"%1\"");
        }
        if (!moved) return;
        // Only the launcher's own files leave the old folder.
        foreach (string f in new[] { Exe, "WebView2Loader.dll", Uninstaller })
            if (!Same(Self, Path.Combine(old, f))) File.Delete(Path.Combine(old, f));
        if (Directory.GetFileSystemEntries(old).Length == 0) Directory.Delete(old);
    }

    static void Link(string path, string dir)
    {
        Type t = Type.GetTypeFromProgID("WScript.Shell");
        dynamic shell = Activator.CreateInstance(t);
        dynamic l = shell.CreateShortcut(path);
        l.TargetPath = Path.Combine(dir, Exe);
        l.WorkingDirectory = dir;
        l.Description = "Minecraft launcher";
        l.Save();
    }

    static string LinkTarget(string path, string none)
    {
        if (!File.Exists(path)) return none;
        dynamic shell = Activator.CreateInstance(Type.GetTypeFromProgID("WScript.Shell"));
        return shell.CreateShortcut(path).TargetPath;
    }

    static int Update(string dir)
    {
        dir = Path.GetFullPath(dir);
        if (!File.Exists(Path.Combine(dir, Exe))) throw new Exception("QZI Launcher was not found in " + dir + ".");
        for (int i = 0; i < 40 && Running(dir).Count > 0; i++) Thread.Sleep(250);
        Install(dir, false, false);
        Process.Start(Path.Combine(dir, Exe));
        return 0;
    }

    static int Uninstall(bool silent)
    {
        string dir = Path.GetDirectoryName(Self);
        if (!File.Exists(Path.Combine(dir, Exe))) throw new Exception("QZI Launcher was not found in " + dir + ".");
        string data = DataDir();
        if (!silent && MessageBox.Show("Remove QZI Launcher from this computer?\n\nYour profiles, worlds and settings are kept in\n" + data, App, MessageBoxButtons.OKCancel, MessageBoxIcon.Question) != DialogResult.OK) return 2;
        if (Running(dir).Count > 0) throw new Exception("QZI Launcher is running. Close it and try again.");
        foreach (string l in new[] { DesktopLink, MenuLink })
            if (string.Equals(LinkTarget(l, ""), Path.Combine(dir, Exe), StringComparison.OrdinalIgnoreCase)) File.Delete(l);
        foreach (string f in Files) File.Delete(Path.Combine(dir, f));
        Registry.CurrentUser.DeleteSubKeyTree(Key, false);
        Registry.CurrentUser.DeleteSubKeyTree(LinkKey, false);
        // A program cannot delete itself while it runs. rmdir removes the folder only when nothing else is inside.
        ProcessStartInfo i = new ProcessStartInfo("cmd.exe", "/c ping -n 3 127.0.0.1 >nul & del \"" + Self + "\" & rmdir \"" + dir + "\"") { CreateNoWindow = true, UseShellExecute = false, WorkingDirectory = Path.GetTempPath() };
        Process.Start(i);
        if (!silent) MessageBox.Show("QZI Launcher was removed.", App, MessageBoxButtons.OK, MessageBoxIcon.Information);
        return 0;
    }

    static bool HasWebView()
    {
        const string id = @"Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
        foreach (string k in new[] { @"HKEY_LOCAL_MACHINE\SOFTWARE\WOW6432Node\" + id, @"HKEY_LOCAL_MACHINE\SOFTWARE\" + id, @"HKEY_CURRENT_USER\Software\" + id })
        {
            string v = Registry.GetValue(k, "pv", null) as string;
            if (!string.IsNullOrEmpty(v) && v != "0.0.0.0") return true;
        }
        return false;
    }

    class Window : Form
    {
        static readonly Color Ink = Color.FromArgb(245, 245, 245), Dim = Color.FromArgb(160, 160, 160), Accent = Color.FromArgb(245, 245, 245), Field = Color.FromArgb(36, 36, 36);
        readonly TextBox dir = new TextBox(), mc = new TextBox();
        readonly CheckBox desktop = new CheckBox(), menu = new CheckBox();
        readonly Button go = new Button(), browse = new Button(), browseMc = new Button();
        readonly Label title = new Label(), text = new Label(), place = new Label(), placeMc = new Label();
        readonly Image logo = Image.FromStream(Assembly.GetExecutingAssembly().GetManifestResourceStream("icon.png"));
        bool done;

        public Window()
        {
            Text = App + " Setup";
            Icon = Icon.ExtractAssociatedIcon(Self);
            AutoScaleDimensions = new SizeF(96, 96);
            AutoScaleMode = AutoScaleMode.Dpi;
            ClientSize = new Size(560, 470);
            FormBorderStyle = FormBorderStyle.FixedSingle;
            MaximizeBox = false;
            StartPosition = FormStartPosition.CenterScreen;
            DoubleBuffered = true;
            BackColor = Color.FromArgb(9, 9, 9);
            ForeColor = Ink;
            Font = new Font("Segoe UI", 10);
            Put(title, 132, 42, 400, 40, App);
            title.Font = new Font("Bahnschrift", 21, FontStyle.Bold);
            Put(text, 134, 84, 400, 48, "Version " + Version + ". Fast, clean and made for modded Minecraft.");
            text.ForeColor = Dim;
            Put(place, 32, 164, 400, 24, "QZI Launcher folder");
            Box(dir, 190, DefaultDir(), place.Text);
            Flat(browse, 436, 188, 92, 31, "Browse", Field);
            Put(placeMc, 32, 234, 500, 24, "Minecraft folder (profiles, worlds, mods and game files)");
            Box(mc, 260, DataDir(), placeMc.Text);
            Flat(browseMc, 436, 258, 92, 31, "Browse", Field);
            browseMc.AccessibleName = "Browse for the Minecraft folder";
            Check(desktop, 32, 308, "Create a desktop shortcut");
            Check(menu, 32, 338, "Add to the Start menu");
            Flat(go, 372, 400, 156, 42, "Install", Accent);
            go.Font = new Font("Bahnschrift", 12, FontStyle.Bold);
            Controls.AddRange(new Control[] { dir, browse, mc, browseMc, desktop, menu, go, title, text, place, placeMc });
            AcceptButton = go;
            browse.Click += delegate { Browse(dir, App); };
            browseMc.Click += delegate { Browse(mc, "QZI Minecraft"); };
            go.Click += delegate { if (done) { Process.Start(Path.Combine(dir.Text, Exe)); Close(); } else Start(); };
        }

        void Browse(TextBox box, string name)
        {
            using (FolderBrowserDialog d = new FolderBrowserDialog { Description = "Choose the folder for " + name, SelectedPath = box.Text })
                if (d.ShowDialog(this) == DialogResult.OK) box.Text = Path.GetFileName(d.SelectedPath) == name ? d.SelectedPath : Path.Combine(d.SelectedPath, name);
        }

        static void Box(TextBox t, int y, string s, string name)
        {
            t.SetBounds(34, y, 392, 30);
            t.Text = s;
            t.BackColor = Field;
            t.ForeColor = Ink;
            t.BorderStyle = BorderStyle.FixedSingle;
            t.AccessibleName = name;
        }

        static void Put(Label l, int x, int y, int w, int h, string s) { l.SetBounds(x, y, w, h); l.Text = s; l.BackColor = Color.Transparent; }

        static void Check(CheckBox c, int x, int y, string s) { c.SetBounds(x, y, 400, 26); c.Text = s; c.Checked = true; c.BackColor = Color.Transparent; }

        static void Flat(Button b, int x, int y, int w, int h, string s, Color c)
        {
            b.SetBounds(x, y, w, h);
            b.Text = s;
            b.FlatStyle = FlatStyle.Flat;
            b.FlatAppearance.BorderSize = 0;
            b.BackColor = c;
            b.ForeColor = c == Accent ? Color.FromArgb(10, 10, 10) : Color.White;
        }

        void Start()
        {
            string path, data, before = DataDir();
            try { path = Path.GetFullPath(dir.Text.Trim()); data = Path.GetFullPath(mc.Text.Trim()); }
            catch (Exception) { MessageBox.Show(this, "Enter a valid folder.", App); return; }
            bool copy = !Same(before, data) && Directory.Exists(Path.Combine(before, "profiles"));
            if (copy && MessageBox.Show(this, "Copy your profiles, worlds and game files to\n" + data + "?\n\nThis can take a few minutes. The old folder is kept until you delete it yourself:\n" + before, App, MessageBoxButtons.OKCancel, MessageBoxIcon.Question) != DialogResult.OK) return;
            if (!HasWebView() && MessageBox.Show(this, "The launcher needs the free Microsoft Edge WebView2 Runtime, which is not installed. Open the download page now?", App, MessageBoxButtons.YesNo) == DialogResult.Yes)
                Process.Start("https://developer.microsoft.com/microsoft-edge/webview2/#download-section");
            go.Enabled = false;
            go.Text = copy ? "Copying" : "Installing";
            bool d = desktop.Checked, m = menu.Checked;
            Thread t = new Thread(delegate ()
            {
                string error = null;
                try { PlaceMinecraft(data); Install(path, d, m); } catch (Exception e) { error = e.Message; }
                BeginInvoke((Action)delegate
                {
                    go.Enabled = true;
                    if (error != null) { go.Text = "Install"; MessageBox.Show(this, error, App, MessageBoxButtons.OK, MessageBoxIcon.Error); return; }
                    done = true;
                    dir.Text = path;
                    foreach (Control c in new Control[] { dir, browse, mc, browseMc, desktop, menu, place, placeMc }) c.Visible = false;
                    text.Text = "The launcher is ready. You can remove it at any time in the Windows settings.";
                    go.Text = "Start launcher";
                });
            });
            t.SetApartmentState(ApartmentState.STA);
            t.IsBackground = true;
            t.Start();
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            using (LinearGradientBrush b = new LinearGradientBrush(ClientRectangle, Color.FromArgb(36, 36, 36), Color.FromArgb(9, 9, 9), 55f)) e.Graphics.FillRectangle(b, ClientRectangle);
            e.Graphics.InterpolationMode = InterpolationMode.HighQualityBicubic;
            float k = ClientSize.Width / 560f;
            e.Graphics.DrawImage(logo, 32 * k, 40 * k, 84 * k, 84 * k);
        }
    }
}
