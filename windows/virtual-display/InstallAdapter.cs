// Loaded only by the explicit, elevated setup.ps1 -Install path. Register one
// root-enumerated display adapter, the Device Manager "Add legacy hardware" flow.
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;

public static class OkomVddSetup
{
    private const string HardwareId = @"Root\MttVDD";
    private const int GenerateId = 1, HardwareIdProperty = 1;
    private const int RegisterDevice = 0x19, RemoveDevice = 5, RestartFlags = 0x80 | 0x100;

    [StructLayout(LayoutKind.Sequential)]
    private struct Device
    {
        public int Size;
        public Guid Class;
        public int Instance;
        public IntPtr Reserved;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct InstallParams
    {
        public int Size, Flags, FlagsEx;
        public IntPtr Parent, Handler, Context, Queue, InstallReserved;
        public int Reserved;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 260)] public string Path;
    }

    [DllImport("setupapi.dll", SetLastError = true)]
    private static extern IntPtr SetupDiCreateDeviceInfoList(ref Guid group, IntPtr parent);

    [DllImport("setupapi.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    private static extern bool SetupDiCreateDeviceInfo(IntPtr set, string name, ref Guid group,
        string description, IntPtr parent, int flags, ref Device device);

    [DllImport("setupapi.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    private static extern bool SetupDiSetDeviceRegistryProperty(IntPtr set, ref Device device,
        int property, byte[] bytes, int length);

    [DllImport("setupapi.dll", SetLastError = true)]
    private static extern bool SetupDiCallClassInstaller(int function, IntPtr set, ref Device device);

    [DllImport("setupapi.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    private static extern bool SetupDiGetDeviceInstallParams(IntPtr set, ref Device device, ref InstallParams parameters);

    [DllImport("setupapi.dll")]
    private static extern bool SetupDiDestroyDeviceInfoList(IntPtr set);

    [DllImport("newdev.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    private static extern bool UpdateDriverForPlugAndPlayDevices(IntPtr parent, string hardwareId,
        string inf, int flags, out bool restart);

    private static void Check(bool success)
    {
        if (!success) throw new Win32Exception(Marshal.GetLastWin32Error());
    }

    public static bool Install(string inf)
    {
        Guid display = new Guid("4D36E968-E325-11CE-BFC1-08002BE10318");
        IntPtr set = SetupDiCreateDeviceInfoList(ref display, IntPtr.Zero);
        Check(set != new IntPtr(-1));
        var device = new Device { Size = Marshal.SizeOf(typeof(Device)) };
        try
        {
            Check(SetupDiCreateDeviceInfo(set, "DISPLAY", ref display, null, IntPtr.Zero, GenerateId, ref device));
            byte[] ids = Encoding.Unicode.GetBytes(HardwareId + "\0\0"); // REG_MULTI_SZ
            Check(SetupDiSetDeviceRegistryProperty(set, ref device, HardwareIdProperty, ids, ids.Length));
            Check(SetupDiCallClassInstaller(RegisterDevice, set, ref device));
            try
            {
                var parameters = new InstallParams { Size = Marshal.SizeOf(typeof(InstallParams)) };
                Check(SetupDiGetDeviceInstallParams(set, ref device, ref parameters));
                bool restart;
                // Use ordinary ranking, signature validation and publisher confirmation.
                Check(UpdateDriverForPlugAndPlayDevices(IntPtr.Zero, HardwareId, inf, 0, out restart));
                return restart || (parameters.Flags & RestartFlags) != 0;
            }
            catch (Exception error)
            {
                // Target only the devnode just created in this private device set.
                if (!SetupDiCallClassInstaller(RemoveDevice, set, ref device))
                    throw new InvalidOperationException(error.Message + " Remove the newly added Root\\MttVDD device in Device Manager.", error);
                throw;
            }
        }
        finally { SetupDiDestroyDeviceInfoList(set); }
    }
}
