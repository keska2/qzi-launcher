package qzi.ingame;

import java.lang.invoke.MethodHandle;
import java.lang.invoke.MethodHandles;
import java.lang.invoke.MethodType;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.UUID;

/** Called from inside Minecraft. Never throws, because the game would crash. */
public final class Badge {
    private static Names n;
    private static volatile Game game;
    private static volatile boolean broken, hasIcon;
    private static volatile ClassLoader minecraft;

    static void start(Names names) {
        n = names;
    }

    /** The name in the player list. */
    public static Object tab(Object name, Object info) {
        if (broken || name == null || info == null || Online.nobody()) return name;
        try {
            Game g = game(info);
            return Online.has((UUID) g.profileId.invoke(g.getProfile.invoke(info))) ? g.mark(name) : name;
        } catch (Throwable e) {
            return fail(name, e);
        }
    }

    /** The name above an entity. */
    public static Object tag(Object name, Object entity) {
        if (broken || name == null || entity == null || Online.nobody()) return name;
        try {
            Game g = game(entity);
            return g.player.isInstance(entity) && Online.has((UUID) g.getUuid.invoke(entity)) ? g.mark(name) : name;
        } catch (Throwable e) {
            return fail(name, e);
        }
    }

    /** Minecraft collects its own files. The icon is added there, so no resource pack shows up in the list. */
    public static void assets(Object builder) {
        minecraft = builder.getClass().getClassLoader();
        try {
            Path dir = Path.of(System.getProperty("qzi.assets"));
            if (!Files.isDirectory(dir.resolve("qzi"))) return;
            Class<?> c = builder.getClass();
            Class<?> type = Class.forName(n.packType.replace('/', '.'), false, c.getClassLoader());
            var field = type.getField(n.clientResources);
            c.getMethod(n.expose, String[].class).invoke(builder, (Object) new String[] {"qzi"});
            c.getMethod(n.pushAssets, type, Path.class).invoke(builder, field.get(null), dir);
            hasIcon = true;
        } catch (Throwable e) {
            System.err.println("[QZI] The icon could not be added, a letter is shown instead: " + e);
        }
    }

    /** True once Minecraft collects its files, which it does after its registries are complete. */
    static boolean canLook() {
        return minecraft != null;
    }

    /** Looks everything up before the first name is drawn, so a surprise shows up in the log and not in the frame rate. */
    static void prepare(int players) {
        try {
            if (game == null) game = new Game(n, minecraft, hasIcon);
            game.mark(game.icon);
            System.out.println("[QZI] Icons are ready, " + players + " playing through QZI Launcher");
        } catch (Throwable e) {
            fail(null, e);
        }
    }

    private static Object fail(Object name, Throwable e) {
        broken = true;
        System.err.println("[QZI] Icons are off for this game: " + e);
        return name;
    }

    private static Game game(Object any) throws Throwable {
        Game g = game;
        return g != null ? g : (game = new Game(n, any.getClass().getClassLoader(), hasIcon));
    }

    /** The parts of Minecraft that build a text. */
    private static final class Game {
        final Class<?> player;
        final MethodHandle getProfile, profileId, getUuid, empty, append;
        final Object icon;

        Game(Names n, ClassLoader loader, boolean hasIcon) throws Throwable {
            var find = MethodHandles.publicLookup();
            player = load(n.player, loader);
            Class<?> component = load(n.component, loader), mutable = load(n.mutable, loader), style = load(n.style, loader);
            var profile = load(n.playerInfo, loader).getMethod(n.getProfile);
            getProfile = find.unreflect(profile);
            profileId = find.unreflect(profile.getReturnType().getMethod("id"));
            getUuid = find.unreflect(load(n.entity, loader).getMethod(n.getUuid));
            empty = find.findStatic(component, n.empty, MethodType.methodType(mutable));
            append = find.findVirtual(mutable, n.append, MethodType.methodType(mutable, component));
            MethodHandle literal = find.findStatic(component, n.literal, MethodType.methodType(mutable, String.class));
            Object look = style.getField(n.emptyStyle).get(null);
            look = style.getMethod(n.withColor, int.class).invoke(look, 0xffffff);
            if (hasIcon) {
                Class<?> id = load(n.identifier, loader), font = load(n.font, loader);
                Object where = id.getMethod(n.identifierOf, String.class, String.class).invoke(null, "qzi", "icon");
                look = style.getMethod(n.withFont, font).invoke(look, load(n.fontResource, loader).getConstructor(id).newInstance(where));
                look = style.getMethod(n.withoutShadow).invoke(look);
            }
            // The space belongs to the icon font too, so a style of the name cannot change its width.
            Object text = literal.invoke(hasIcon ? "\ue000 " : "[Q] ");
            icon = find.findVirtual(mutable, n.setStyle, MethodType.methodType(mutable, style)).invoke(text, look);
        }

        Object mark(Object name) throws Throwable {
            return append.invoke(append.invoke(empty.invoke(), icon), name);
        }

        private static Class<?> load(String name, ClassLoader loader) throws ClassNotFoundException {
            return Class.forName(name.replace('/', '.'), false, loader);
        }
    }
}
