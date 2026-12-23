#version 450
layout(binding = 0) uniform sampler2D hud;
layout(push_constant) uniform Params { ivec2 origin; int mode; };
layout(location = 0) out vec4 color;

vec3 linearize(vec3 v) {
    return mix(pow((v + 0.055) / 1.055, vec3(2.4)), v / 12.92, lessThanEqual(v, vec3(0.04045)));
}

vec3 hdr10(vec3 rgb) {
    const mat3 to2020 = mat3(0.627404, 0.069097, 0.016391,
                             0.329283, 0.919540, 0.088013,
                             0.043313, 0.011362, 0.895595);
    vec3 y = pow((to2020 * rgb) * (203.0 / 10000.0), vec3(2610.0 / 16384.0));
    return pow((3424.0 + 2413.0 * 32.0 * y) / (4096.0 + 2392.0 * 32.0 * y), vec3(2523.0 / 32.0));
}

void main() {
    color = texelFetch(hud, ivec2(gl_FragCoord.xy) - origin, 0);
    if (mode != 0 && color.a > 0.0) {
        vec3 rgb = linearize(color.rgb / color.a);
        if (mode == 2) rgb *= 203.0 / 80.0;
        if (mode == 3) rgb = hdr10(rgb);
        color.rgb = rgb * color.a;
    }
}
