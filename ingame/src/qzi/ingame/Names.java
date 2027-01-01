package qzi.ingame;

import java.util.HashMap;
import java.util.Map;

/**
 * Names of Minecraft 1.21.11, read from Loom's mapping file and checked with javap on both game jars
 * (client.jar SHA-1 ba2df812c2d12e0219c489c4cd9a5e1f0760f5bd). Any other version needs its own table.
 */
final class Names {
    String tabOverlay, tabName, playerInfo, getProfile;
    String entityRenderer, nameTag, entity, player, getUuid;
    String component, literal, empty, mutable, append, setStyle;
    String style, emptyStyle, withFont, withColor, withoutShadow, font, fontResource, identifier, identifierOf;
    String packBuilder, packBuild, packInfo, pack, expose, pushAssets, packType, clientResources;

    private static final String TABLE = """
        tabOverlay      net/minecraft/class_355             gkg
        tabName         method_1918                         a
        playerInfo      net/minecraft/class_640             hiq
        getProfile      method_2966                         a
        entityRenderer  net/minecraft/class_897             hwp
        nameTag         method_62426                        c
        entity          net/minecraft/class_1297            cgk
        player          net/minecraft/class_1657            ddm
        getUuid         method_5667                         cY
        component       net/minecraft/class_2561            yh
        literal         method_43470                        b
        empty           method_43473                        i
        mutable         net/minecraft/class_5250            yw
        append          method_10852                        b
        setStyle        method_10862                        b
        style           net/minecraft/class_2583            zf
        emptyStyle      field_24360                         a
        withFont        method_27704                        a
        withColor       method_36139                        a
        withoutShadow   method_75861                        m
        font            net/minecraft/class_11719           ym
        fontResource    net/minecraft/class_11719$class_11721  ym$c
        identifier      net/minecraft/class_2960            amo
        identifierOf    method_60655                        a
        packBuilder     net/minecraft/class_7665            azq
        packBuild       method_45210                        a
        packInfo        net/minecraft/class_9224            azk
        pack            net/minecraft/class_3268            azp
        expose          method_45206                        a
        pushAssets      method_45201                        a
        packType        net/minecraft/class_3264            azn
        clientResources field_14188                         a
        """;

    /** "1.21.11 fabric" has intermediary names, "1.21.11 vanilla" the official ones. */
    static Names of(String game) throws ReflectiveOperationException {
        int column = "1.21.11 fabric".equals(game) ? 1 : "1.21.11 vanilla".equals(game) ? 2 : 0;
        if (column == 0) return null;
        Map<String, String> all = new HashMap<>();
        for (String line : TABLE.split("\n")) {
            String[] c = line.trim().split("\\s+");
            all.put(c[0], c[column]);
        }
        Names n = new Names();
        for (var f : Names.class.getDeclaredFields()) {
            if (f.getType() != String.class || java.lang.reflect.Modifier.isStatic(f.getModifiers())) continue;
            String v = all.get(f.getName());
            if (v == null) throw new NoSuchFieldException(f.getName());
            f.set(n, v);
        }
        return n;
    }
}
