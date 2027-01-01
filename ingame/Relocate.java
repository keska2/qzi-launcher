import java.io.*;
import java.nio.file.*;
import java.util.*;
import java.util.zip.*;
import org.objectweb.asm.*;
import org.objectweb.asm.commons.*;

/** Puts our classes and a renamed copy of ASM into one jar. The same input always gives the same file. */
public class Relocate {
    public static void main(String[] a) throws Exception {
        var all = new TreeMap<String, byte[]>();
        try (var z = new ZipInputStream(new FileInputStream(a[0]))) {
            for (ZipEntry e; (e = z.getNextEntry()) != null; )
                if (e.getName().startsWith("org/objectweb/asm/") && e.getName().endsWith(".class")) all.put(e.getName(), z.readAllBytes());
        }
        try (var files = Files.walk(Path.of(a[1]))) {
            for (Path p : files.filter(Files::isRegularFile).toList()) all.put(p.toString(), Files.readAllBytes(p));
        }
        var map = new Remapper(Opcodes.ASM9) {
            @Override public String map(String n) { return n.replace("org/objectweb/asm/", "qzi/ingame/asm/"); }
        };
        var out = new TreeMap<String, byte[]>();
        for (byte[] b : all.values()) {
            var w = new ClassWriter(0);
            new ClassReader(b).accept(new ClassRemapper(w, map), 0);
            byte[] c = w.toByteArray();
            out.put(new ClassReader(c).getClassName() + ".class", c);
        }
        try (var z = new ZipOutputStream(new FileOutputStream(a[2]))) {
            put(z, "META-INF/MANIFEST.MF", "Manifest-Version: 1.0\r\nPremain-Class: qzi.ingame.Agent\r\nBoot-Class-Path: qzi-ingame.jar\r\n\r\n".getBytes());
            for (var e : out.entrySet()) put(z, e.getKey(), e.getValue());
        }
    }

    static void put(ZipOutputStream z, String name, byte[] data) throws IOException {
        var e = new ZipEntry(name);
        e.setTimeLocal(java.time.LocalDateTime.of(2027, 1, 1, 0, 0));
        z.putNextEntry(e);
        z.write(data);
    }
}
