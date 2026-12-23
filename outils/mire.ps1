# Fenetre animee pour tester la capture : elle se place derriere les autres,
# ne prend pas le focus et se ferme seule.
param([int]$Secondes = 30)
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type -ReferencedAssemblies System.Windows.Forms, System.Drawing @'
using System; using System.Drawing; using System.Windows.Forms; using System.Runtime.InteropServices;
public class Mire : Form {
  [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int w, int t, uint f);
  int n; System.Diagnostics.Stopwatch t = System.Diagnostics.Stopwatch.StartNew(); Font f = new Font("Consolas", 90);
  public Mire(int s) {
    Text = "Replik mire"; FormBorderStyle = FormBorderStyle.None; StartPosition = FormStartPosition.Manual;
    Bounds = new Rectangle(40, 40, 1600, 900); DoubleBuffered = true; ShowInTaskbar = false;
    var timer = new Timer { Interval = 5 };
    timer.Tick += (a, b) => { n++; Invalidate(); if (t.Elapsed.TotalSeconds > s) Close(); };
    timer.Start();
  }
  protected override bool ShowWithoutActivation { get { return true; } }
  protected override void OnShown(EventArgs e) { base.OnShown(e); SetWindowPos(Handle, (IntPtr)1, 0, 0, 0, 0, 0x13); }
  protected override void OnPaint(PaintEventArgs e) {
    var g = e.Graphics; g.Clear(Color.FromArgb(40, 60, 90));
    Brush[] c = { Brushes.Red, Brushes.Lime, Brushes.Blue, Brushes.White, Brushes.Black, Brushes.Yellow };
    for (int i = 0; i < 6; i++) g.FillRectangle(c[i], i * 266, 700, 266, 200);
    g.FillRectangle(Brushes.Orange, (n * 12) % 1600, 300, 80, 300);
    g.DrawString(t.Elapsed.TotalSeconds.ToString("000.000") + "  " + n, f, Brushes.White, 60, 60);
  }
}
'@
[System.Windows.Forms.Application]::Run((New-Object Mire $Secondes))
