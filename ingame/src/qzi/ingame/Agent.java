package qzi.ingame;

import java.lang.instrument.ClassFileTransformer;
import java.lang.instrument.Instrumentation;
import java.security.ProtectionDomain;
import org.objectweb.asm.ClassReader;
import org.objectweb.asm.ClassVisitor;
import org.objectweb.asm.ClassWriter;
import org.objectweb.asm.MethodVisitor;
import org.objectweb.asm.Opcodes;

/**
 * Started by QZI Launcher together with Minecraft. Adds one call to three methods of the game, so that players who
 * use the launcher have its icon in front of their name. If anything does not fit, the game stays as it is.
 */
public final class Agent {
    public static void premain(String args, Instrumentation jvm) {
        try {
            Names names = Names.of(System.getProperty("qzi.names"));
            if (names == null) return;
            Badge.start(names);
            jvm.addTransformer(new Patch(names));
            Online.start(System.getProperty("qzi.online"), System.getProperty("qzi.id"), System.getProperty("qzi.key"));
        } catch (Throwable e) {
            System.err.println("[QZI] No icons in this game: " + e);
        }
    }

    private record Patch(Names n) implements ClassFileTransformer {
        @Override
        public byte[] transform(ClassLoader loader, String name, Class<?> old, ProtectionDomain domain, byte[] code) {
            if (name == null || old != null) return null;
            try {
                if (name.equals(n.tabOverlay)) return patch(code, n.tabName, "(L" + n.playerInfo + ";)L" + n.component + ";", "tab");
                if (name.equals(n.entityRenderer)) return patch(code, n.nameTag, "(L" + n.entity + ";)L" + n.component + ";", "tag");
                if (name.equals(n.packBuilder)) return patch(code, n.packBuild, "(L" + n.packInfo + ";)L" + n.pack + ";", "assets");
            } catch (Throwable e) {
                System.err.println("[QZI] " + name + " was left unchanged: " + e);
            }
            return null;
        }

        private byte[] patch(byte[] code, String method, String desc, String hook) {
            ClassReader in = new ClassReader(code);
            // Only simple calls are added, so the stack maps stay valid.
            ClassWriter out = new ClassWriter(in, ClassWriter.COMPUTE_MAXS);
            boolean[] found = {false};
            in.accept(new ClassVisitor(Opcodes.ASM9, out) {
                @Override
                public MethodVisitor visitMethod(int access, String name, String d, String signature, String[] errors) {
                    MethodVisitor to = super.visitMethod(access, name, d, signature, errors);
                    if (!name.equals(method) || !d.equals(desc)) return to;
                    found[0] = true;
                    return new MethodVisitor(Opcodes.ASM9, to) {
                        @Override
                        public void visitCode() {
                            super.visitCode();
                            if (!hook.equals("assets")) return;
                            super.visitVarInsn(Opcodes.ALOAD, 0);
                            super.visitMethodInsn(Opcodes.INVOKESTATIC, "qzi/ingame/Badge", hook, "(Ljava/lang/Object;)V", false);
                        }

                        @Override
                        public void visitInsn(int op) {
                            if (op == Opcodes.ARETURN && !hook.equals("assets")) {
                                super.visitVarInsn(Opcodes.ALOAD, 1);
                                super.visitMethodInsn(Opcodes.INVOKESTATIC, "qzi/ingame/Badge", hook, "(Ljava/lang/Object;Ljava/lang/Object;)Ljava/lang/Object;", false);
                                super.visitTypeInsn(Opcodes.CHECKCAST, n.component);
                            }
                            super.visitInsn(op);
                        }
                    };
                }
            }, 0);
            if (!found[0]) throw new IllegalStateException(method + " not found");
            return out.toByteArray();
        }
    }
}
