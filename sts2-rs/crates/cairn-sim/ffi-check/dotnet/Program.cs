// dotnet run -- /full/path/to/libcairn_sim.{so,dylib} | cairn_sim.dll  TAPE.jsonl FLOOR GAME_VERSION
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json.Nodes;

static class FfiCheck
{
    const string LibraryName = "cairn_sim";
    static string _path = "";

    [DllImport(LibraryName, EntryPoint = "cairn_sim_call", CallingConvention = CallingConvention.Cdecl)]
    static extern int NativeCall([MarshalAs(UnmanagedType.LPUTF8Str)] string method, byte[] request, UIntPtr requestLen,
        out IntPtr response, out UIntPtr responseLen);

    [DllImport(LibraryName, EntryPoint = "cairn_sim_free", CallingConvention = CallingConvention.Cdecl)]
    static extern void NativeFree(IntPtr response, UIntPtr responseLen);

    static IntPtr Resolve(string name, Assembly assembly, DllImportSearchPath? path)
    {
        if (name != LibraryName) return IntPtr.Zero;
        bool ok = NativeLibrary.TryLoad(_path, out var handle);
        Console.WriteLine($"NativeLibrary.TryLoad({_path}) = {ok}");
        return ok ? handle : IntPtr.Zero;
    }

    static (int, string) Call(string method, string request)
    {
        byte[] req = Encoding.UTF8.GetBytes(request);
        int code = NativeCall(method, req, (UIntPtr)req.Length, out var resp, out var len);
        string json = Marshal.PtrToStringUTF8(resp, checked((int)len.ToUInt64())) ?? "";
        NativeFree(resp, len);
        Console.WriteLine($"{method} -> {code}, {json.Length} chars: {(json.Length > 300 ? json[..300] + "..." : json)}");
        return (code, json);
    }

    static int Main(string[] args)
    {
        if (args.Length != 4) { Console.Error.WriteLine("usage: LIBRARY TAPE.jsonl FLOOR GAME_VERSION"); return 2; }
        _path = Path.GetFullPath(args[0]);
        Console.WriteLine($"{RuntimeInformation.OSDescription} {RuntimeInformation.ProcessArchitecture}");
        NativeLibrary.SetDllImportResolver(typeof(FfiCheck).Assembly, Resolve);
        var (code, json) = Call("version", "{}");
        if (code != 0 || JsonNode.Parse(json)?["engine_commit"] == null) return 1;
        var req = new JsonObject
        {
            ["rows"] = File.ReadAllText(args[1]),
            ["floor"] = int.Parse(args[2]),
            ["game_version"] = args[3],
        };
        (code, json) = Call("seek", req.ToJsonString());
        if (code != 0 || JsonNode.Parse(json)?["save"] is not JsonObject) return 1;
        Console.WriteLine("ok");
        return 0;
    }
}
