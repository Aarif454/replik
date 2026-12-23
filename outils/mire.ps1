# Fenetre animee pour tester la capture : elle se place derriere les autres,
# ne prend pas le focus et se ferme seule.
param([int]$Secondes = 30)
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type -ReferencedAssemblies System.Windows.Forms, System.Drawing @'
using System; using System.Drawing; using System.Windows.Forms; using System.Runtime.InteropServices;
public class Mire : Form {
  [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int w, int t, uint f);
  int n; System.Diagnostics.Stopwatch t = System.Diagnostics.Stopwatch.StartNew(); Font f = new Font("Consolas", 90);
  // Un bip tres discret toutes les 2 s, en meme temps qu'un flash blanc.
  static System.IO.Stream Bips(int s) {
    int r = 48000; var m = new System.IO.MemoryStream(); var w = new System.IO.BinaryWriter(m);
    w.Write("RIFF".ToCharArray()); w.Write(36 + s * r * 2); w.Write("WAVEfmt ".ToCharArray());
    w.Write(16); w.Write((short)1); w.Write((short)1); w.Write(r); w.Write(r * 2); w.Write((short)2); w.Write((short)16);
    w.Write("data".ToCharArray()); w.Write(s * r * 2);
    for (int i = 0; i < s * r; i++) w.Write((short)(i % (2 * r) < r / 10 ? 500 * Math.Sin(i * 2 * Math.PI * 1000 / r) : 0));
    m.Position = 0; return m;
  }
  System.Media.SoundPlayer son;
  public Mire(int s) {
    son = new System.Media.SoundPlayer(Bips(s)); son.Load();
    Text = "Replik mire"; FormBorderStyle = FormBorderStyle.None; StartPosition = FormStartPosition.Manual;
    Bounds = new Rectangle(40, 40, 1600, 900); DoubleBuffered = true; ShowInTaskbar = false;
    var timer = new Timer { Interval = 5 };
    timer.Tick += (a, b) => { n++; Invalidate(); if (t.Elapsed.TotalSeconds > s) Close(); };
    timer.Start();
  }
  protected override bool ShowWithoutActivation { get { return true; } }
  protected override void OnShown(EventArgs e) { base.OnShown(e); SetWindowPos(Handle, (IntPtr)1, 0, 0, 0, 0, 0x13); son.Play(); t.Restart(); }
  protected override void OnPaint(PaintEventArgs e) {
    var g = e.Graphics; g.Clear(t.Elapsed.TotalSeconds % 2 < 0.1 ? Color.White : Color.FromArgb(40, 60, 90));
    Brush[] c = { Brushes.Red, Brushes.Lime, Brushes.Blue, Brushes.White, Brushes.Black, Brushes.Yellow };
    for (int i = 0; i < 6; i++) g.FillRectangle(c[i], i * 266, 700, 266, 200);
    g.FillRectangle(Brushes.Orange, (n * 12) % 1600, 300, 80, 300);
    g.DrawString(t.Elapsed.TotalSeconds.ToString("000.000") + "  " + n, f, Brushes.White, 60, 60);
  }
}
'@
[System.Windows.Forms.Application]::Run((New-Object Mire $Secondes))
