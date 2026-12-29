package dev.phonedesksync.playfixture.tone;

/** A one-second cyclic, synthetic and original sine-wave test signal. */
public final class ToneSignal {
    public static final int RATE = 48000;
    public static final int FREQ = 997;
    public static final double LEVEL = 0.12;

    private ToneSignal() {}

    public static short[] samples() {
        short[] result = new short[RATE];
        for (int i = 0; i < result.length; i++) {
            result[i] = (short) Math.round(Short.MAX_VALUE * LEVEL *
                StrictMath.sin(2.0 * StrictMath.PI * FREQ * i / RATE));
        }
        return result;
    }
}
