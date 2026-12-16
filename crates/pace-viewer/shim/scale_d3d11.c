// Draws a picture through the sharp scaler with Direct3D 11, in the middle
// of SDL's Direct3D 11 renderer's drawing: SDL has only bilinear filtering
// and no way to run a shader of ours. The same filter as
// shaders/scale.wgsl and shaders/scale.frag, in HLSL, compiled when the
// window first needs it by the system's own compiler (d3dcompiler_47.dll,
// part of Windows 10 and 11).
//
// The caller has SDL draw the picture into a texture of its own size
// first and flushes SDL's queue (SDL_FlushRenderer). This draws into the
// swap chain's back buffer, which is what SDL draws a window into, and
// puts back every piece of the context's state it changes, since SDL sets
// some of its own (the input layout, the vertex shader's constants) only
// once.
//
// Windows only; when to draw this way is the caller's.

#ifdef _WIN32

#define COBJMACROS
#include <d3d11.h>

#include <stdarg.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

// ID3D11Texture2D's identifier, defined here so that the build needs no
// library of identifiers.
static const GUID pace_IID_ID3D11Texture2D = {
    0x6f15aaf2, 0xd208, 0x4e89, {0x9a, 0xb4, 0x48, 0x95, 0x35, 0xd3, 0x4f, 0x9c}};

// d3dcompiler.h's, which the build does not need.
#define PACE_D3DCOMPILE_OPTIMIZATION_LEVEL3 (1 << 15)

typedef HRESULT(WINAPI *compile_fn)(LPCVOID, SIZE_T, LPCSTR, const D3D_SHADER_MACRO *,
                                    ID3DInclude *, LPCSTR, LPCSTR, UINT, UINT, ID3DBlob **,
                                    ID3DBlob **);

static const char shader[] =
    "cbuffer Params : register(b0) {\n"
    "    float2 size;\n"   // the picture's size in stream pixels
    "    float2 unused;\n"
    "    float4 rect;\n"   // where it is drawn: left, top, width, height
    "};\n"
    "Texture2D<float4> picture : register(t0);\n"
    // Catmull-Rom: B = 0, C = 1/2.
    "float weight(float x) {\n"
    "    float a = abs(x);\n"
    "    if (a < 1.0) return (1.5 * a - 2.5) * a * a + 1.0;\n"
    "    if (a < 2.0) return ((-0.5 * a + 2.5) * a - 4.0) * a + 2.0;\n"
    "    return 0.0;\n"
    "}\n"
    // A strip of two triangles over the viewport, which is the rectangle.
    "float4 vs(uint id : SV_VertexID) : SV_Position {\n"
    "    return float4((id & 1) ? 1.0 : -1.0, (id & 2) ? -1.0 : 1.0, 0.0, 1.0);\n"
    "}\n"
    "float4 ps(float4 at : SV_Position) : SV_Target {\n"
    "    float2 k = rect.zw / size;\n"
    "    float2 s = clamp(k, 0.25, 1.0);\n"
    "    float2 c = (at.xy - rect.xy) / k - 0.5;\n"
    "    float2 reach = 2.0 / s;\n"
    "    float2 first = floor(c - reach) + 1.0;\n"
    "    float2 count = ceil(c + reach) - first;\n"
    "    float3 sum = 0.0;\n"
    "    float total = 0.0;\n"
    "    float3 lo = 1.0;\n"
    "    float3 hi = 0.0;\n"
    "    [loop] for (int j = 0; j < 16; j++) {\n"
    "        if (float(j) >= count.y) break;\n"
    "        float ty = first.y + float(j);\n"
    "        float dy = (ty - c.y) * s.y;\n"
    "        float wy = weight(dy);\n"
    "        int y = (int)clamp(ty, 0.0, size.y - 1.0);\n"
    "        [loop] for (int i = 0; i < 16; i++) {\n"
    "            if (float(i) >= count.x) break;\n"
    "            float tx = first.x + float(i);\n"
    "            float dx = (tx - c.x) * s.x;\n"
    "            float w = weight(dx) * wy;\n"
    "            float3 here = picture.Load(int3((int)clamp(tx, 0.0, size.x - 1.0), y, 0)).rgb;\n"
    "            sum += w * here;\n"
    "            total += w;\n"
    "            if (abs(dx) < 1.0 && abs(dy) < 1.0) {\n"
    "                lo = min(lo, here);\n"
    "                hi = max(hi, here);\n"
    "            }\n"
    "        }\n"
    "    }\n"
    "    return float4(clamp(sum / total, lo, hi), 1.0);\n"
    "}\n";

struct params {
    float size[2];
    float unused[2];
    float rect[4];
};

struct pace_d3d11_scaler {
    ID3D11Device *device;
    ID3D11DeviceContext *context;
    ID3D11VertexShader *vs;
    ID3D11PixelShader *ps;
    ID3D11Buffer *params;
    ID3D11RasterizerState *raster;
    // Cached SRV for the last source texture pointer, avoiding per-frame
    // view creation and release while the window keeps its size.
    void *cached_tex;
    ID3D11ShaderResourceView *cached_srv;
};

static void d3d_err(char *err, size_t errlen, const char *fmt, ...) {
    if (!err || errlen == 0) return;
    va_list args;
    va_start(args, fmt);
    vsnprintf(err, errlen, fmt, args);
    va_end(args);
}

void pace_d3d11_scaler_free(struct pace_d3d11_scaler *s) {
    if (!s) return;
    if (s->cached_srv) ID3D11ShaderResourceView_Release(s->cached_srv);
    if (s->raster) ID3D11RasterizerState_Release(s->raster);
    if (s->params) ID3D11Buffer_Release(s->params);
    if (s->ps) ID3D11PixelShader_Release(s->ps);
    if (s->vs) ID3D11VertexShader_Release(s->vs);
    if (s->context) ID3D11DeviceContext_Release(s->context);
    if (s->device) ID3D11Device_Release(s->device);
    free(s);
}

static ID3DBlob *compile(compile_fn fn, const char *entry, const char *target, char *err,
                         size_t errlen) {
    ID3DBlob *code = NULL, *log = NULL;
    HRESULT hr = fn(shader, sizeof shader - 1, "scale", NULL, NULL, entry, target,
                    PACE_D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &code, &log);
    if (FAILED(hr)) {
        d3d_err(err, errlen, "the scaler's %s shader would not compile (0x%08lx): %s", entry,
                (unsigned long)hr, log ? (const char *)ID3D10Blob_GetBufferPointer(log) : "");
        if (code) ID3D10Blob_Release(code);
        code = NULL;
    }
    if (log) ID3D10Blob_Release(log);
    return code;
}

// Makes the scaler on `device_ptr`, the renderer's ID3D11Device. Returns
// NULL with `err` filled.
struct pace_d3d11_scaler *pace_d3d11_scaler_new(void *device_ptr, char *err, size_t errlen) {
    HMODULE compiler = LoadLibraryW(L"d3dcompiler_47.dll");
    compile_fn fn = compiler ? (compile_fn)(void *)GetProcAddress(compiler, "D3DCompile") : NULL;
    if (!fn) {
        d3d_err(err, errlen, "Windows' shader compiler (d3dcompiler_47.dll) is missing");
        return NULL;
    }
    struct pace_d3d11_scaler *s = calloc(1, sizeof *s);
    if (!s) {
        d3d_err(err, errlen, "out of memory");
        return NULL;
    }
    s->device = (ID3D11Device *)device_ptr;
    ID3D11Device_AddRef(s->device);
    ID3D11Device_GetImmediateContext(s->device, &s->context);
    ID3DBlob *vs = compile(fn, "vs", "vs_4_0", err, errlen);
    ID3DBlob *ps = vs ? compile(fn, "ps", "ps_4_0", err, errlen) : NULL;
    HRESULT hr = E_FAIL;
    if (ps) {
        hr = ID3D11Device_CreateVertexShader(s->device, ID3D10Blob_GetBufferPointer(vs),
                                             ID3D10Blob_GetBufferSize(vs), NULL, &s->vs);
        if (SUCCEEDED(hr))
            hr = ID3D11Device_CreatePixelShader(s->device, ID3D10Blob_GetBufferPointer(ps),
                                                ID3D10Blob_GetBufferSize(ps), NULL, &s->ps);
        if (FAILED(hr)) d3d_err(err, errlen, "the scaler's shaders were refused (0x%08lx)", hr);
    }
    if (vs) ID3D10Blob_Release(vs);
    if (ps) ID3D10Blob_Release(ps);
    if (SUCCEEDED(hr)) {
        D3D11_BUFFER_DESC desc = {
            .ByteWidth = sizeof(struct params),
            .Usage = D3D11_USAGE_DYNAMIC,
            .BindFlags = D3D11_BIND_CONSTANT_BUFFER,
            .CPUAccessFlags = D3D11_CPU_ACCESS_WRITE,
        };
        hr = ID3D11Device_CreateBuffer(s->device, &desc, NULL, &s->params);
        D3D11_RASTERIZER_DESC raster = {
            .FillMode = D3D11_FILL_SOLID,
            .CullMode = D3D11_CULL_NONE,
            .DepthClipEnable = TRUE,
        };
        if (SUCCEEDED(hr)) hr = ID3D11Device_CreateRasterizerState(s->device, &raster, &s->raster);
        if (FAILED(hr)) d3d_err(err, errlen, "cannot set up the scaler (0x%08lx)", hr);
    }
    // The compiler stays loaded: a later window may need it again.
    if (FAILED(hr)) {
        pace_d3d11_scaler_free(s);
        return NULL;
    }
    return s;
}

// Draws `width` x `height` texels of `texture_ptr` (an ID3D11Texture2D
// SDL can draw into and sample) over the rectangle at `x`, `y` of `w` x
// `h` pixels in `swapchain_ptr`'s back buffer (an IDXGISwapChain). Returns
// 0 with `err` filled when it could not.
int pace_d3d11_scaler_draw(struct pace_d3d11_scaler *s, void *swapchain_ptr, void *texture_ptr,
                           int width, int height, int x, int y, int w, int h, char *err,
                           size_t errlen) {
    ID3D11DeviceContext *ctx = s->context;
    ID3D11Texture2D *back = NULL;
    ID3D11RenderTargetView *target = NULL;
    HRESULT hr = IDXGISwapChain_GetBuffer((IDXGISwapChain *)swapchain_ptr, 0,
                                          &pace_IID_ID3D11Texture2D, (void **)&back);
    if (SUCCEEDED(hr))
        hr = ID3D11Device_CreateRenderTargetView(s->device, (ID3D11Resource *)back, NULL, &target);
    if (SUCCEEDED(hr) && (s->cached_tex != texture_ptr || !s->cached_srv)) {
        if (s->cached_srv) {
            ID3D11ShaderResourceView_Release(s->cached_srv);
            s->cached_srv = NULL;
        }
        s->cached_tex = NULL;
        hr = ID3D11Device_CreateShaderResourceView(s->device, (ID3D11Resource *)texture_ptr, NULL,
                                                   &s->cached_srv);
        if (SUCCEEDED(hr)) s->cached_tex = texture_ptr;
    }
    ID3D11ShaderResourceView *view = s->cached_srv;
    D3D11_MAPPED_SUBRESOURCE mapped;
    if (SUCCEEDED(hr))
        hr = ID3D11DeviceContext_Map(ctx, (ID3D11Resource *)s->params, 0, D3D11_MAP_WRITE_DISCARD,
                                     0, &mapped);
    if (FAILED(hr)) {
        d3d_err(err, errlen, "cannot set up the scaler's drawing (0x%08lx)", (unsigned long)hr);
        if (target) ID3D11RenderTargetView_Release(target);
        if (back) ID3D11Texture2D_Release(back);
        return 0;
    }
    struct params params = {
        .size = {(float)width, (float)height},
        .rect = {(float)x, (float)y, (float)w, (float)h},
    };
    memcpy(mapped.pData, &params, sizeof params);
    ID3D11DeviceContext_Unmap(ctx, (ID3D11Resource *)s->params, 0);

    // SDL's state, to put back.
    ID3D11InputLayout *layout = NULL;
    D3D11_PRIMITIVE_TOPOLOGY topology;
    ID3D11VertexShader *old_vs = NULL;
    ID3D11PixelShader *old_ps = NULL;
    ID3D11Buffer *vs_constants = NULL, *ps_constants = NULL;
    ID3D11ShaderResourceView *old_view = NULL;
    ID3D11RasterizerState *old_raster = NULL;
    D3D11_VIEWPORT viewports[D3D11_VIEWPORT_AND_SCISSORRECT_OBJECT_COUNT_PER_PIPELINE];
    UINT viewport_count = D3D11_VIEWPORT_AND_SCISSORRECT_OBJECT_COUNT_PER_PIPELINE;
    ID3D11RenderTargetView *old_target = NULL;
    ID3D11DepthStencilView *old_depth = NULL;
    ID3D11BlendState *old_blend = NULL;
    FLOAT blend_factor[4];
    UINT sample_mask;
    ID3D11DepthStencilState *old_stencil = NULL;
    UINT stencil_ref;
    ID3D11DeviceContext_IAGetInputLayout(ctx, &layout);
    ID3D11DeviceContext_IAGetPrimitiveTopology(ctx, &topology);
    ID3D11DeviceContext_VSGetShader(ctx, &old_vs, NULL, NULL);
    ID3D11DeviceContext_PSGetShader(ctx, &old_ps, NULL, NULL);
    ID3D11DeviceContext_VSGetConstantBuffers(ctx, 0, 1, &vs_constants);
    ID3D11DeviceContext_PSGetConstantBuffers(ctx, 0, 1, &ps_constants);
    ID3D11DeviceContext_PSGetShaderResources(ctx, 0, 1, &old_view);
    ID3D11DeviceContext_RSGetState(ctx, &old_raster);
    ID3D11DeviceContext_RSGetViewports(ctx, &viewport_count, viewports);
    ID3D11DeviceContext_OMGetRenderTargets(ctx, 1, &old_target, &old_depth);
    ID3D11DeviceContext_OMGetBlendState(ctx, &old_blend, blend_factor, &sample_mask);
    ID3D11DeviceContext_OMGetDepthStencilState(ctx, &old_stencil, &stencil_ref);

    // Bind the swap chain's back buffer as the render target BEFORE binding
    // `texture_ptr` as a shader resource: SDL's D3D11 backend switches render
    // targets lazily, so `texture_ptr` is still bound as an OM render target
    // on entry. Binding it as an SRV first triggers D3D11's RTV/SRV hazard
    // tracker, which silently forces SRV slot 0 to NULL and draws solid black.
    D3D11_VIEWPORT viewport = {(FLOAT)x, (FLOAT)y, (FLOAT)w, (FLOAT)h, 0.0f, 1.0f};
    ID3D11DeviceContext_OMSetRenderTargets(ctx, 1, &target, NULL);
    ID3D11DeviceContext_IASetInputLayout(ctx, NULL);
    ID3D11DeviceContext_IASetPrimitiveTopology(ctx, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
    ID3D11DeviceContext_VSSetShader(ctx, s->vs, NULL, 0);
    ID3D11DeviceContext_PSSetShader(ctx, s->ps, NULL, 0);
    ID3D11DeviceContext_PSSetConstantBuffers(ctx, 0, 1, &s->params);
    ID3D11DeviceContext_PSSetShaderResources(ctx, 0, 1, &view);
    ID3D11DeviceContext_RSSetState(ctx, s->raster);
    ID3D11DeviceContext_RSSetViewports(ctx, 1, &viewport);
    ID3D11DeviceContext_OMSetBlendState(ctx, NULL, NULL, 0xffffffff);
    ID3D11DeviceContext_OMSetDepthStencilState(ctx, NULL, 0);
    ID3D11DeviceContext_Draw(ctx, 4, 0);

    // Clear our SRV before restoring `old_target` (which may still be
    // `texture_ptr`) so the reverse RTV/SRV hazard cannot occur either.
    ID3D11ShaderResourceView *no_view = NULL;
    ID3D11DeviceContext_PSSetShaderResources(ctx, 0, 1, &no_view);
    ID3D11DeviceContext_OMSetRenderTargets(ctx, 1, &old_target, old_depth);
    ID3D11DeviceContext_IASetInputLayout(ctx, layout);
    ID3D11DeviceContext_IASetPrimitiveTopology(ctx, topology);
    ID3D11DeviceContext_VSSetShader(ctx, old_vs, NULL, 0);
    ID3D11DeviceContext_PSSetShader(ctx, old_ps, NULL, 0);
    ID3D11DeviceContext_VSSetConstantBuffers(ctx, 0, 1, &vs_constants);
    ID3D11DeviceContext_PSSetConstantBuffers(ctx, 0, 1, &ps_constants);
    ID3D11DeviceContext_PSSetShaderResources(ctx, 0, 1, &old_view);
    ID3D11DeviceContext_RSSetState(ctx, old_raster);
    ID3D11DeviceContext_RSSetViewports(ctx, viewport_count, viewports);
    ID3D11DeviceContext_OMSetBlendState(ctx, old_blend, blend_factor, sample_mask);
    ID3D11DeviceContext_OMSetDepthStencilState(ctx, old_stencil, stencil_ref);
    // The references the Get calls took.
    if (layout) ID3D11InputLayout_Release(layout);
    if (old_vs) ID3D11VertexShader_Release(old_vs);
    if (old_ps) ID3D11PixelShader_Release(old_ps);
    if (vs_constants) ID3D11Buffer_Release(vs_constants);
    if (ps_constants) ID3D11Buffer_Release(ps_constants);
    if (old_view) ID3D11ShaderResourceView_Release(old_view);
    if (old_raster) ID3D11RasterizerState_Release(old_raster);
    if (old_target) ID3D11RenderTargetView_Release(old_target);
    if (old_depth) ID3D11DepthStencilView_Release(old_depth);
    if (old_blend) ID3D11BlendState_Release(old_blend);
    if (old_stencil) ID3D11DepthStencilState_Release(old_stencil);

    ID3D11RenderTargetView_Release(target);
    ID3D11Texture2D_Release(back);
    return 1;
}

#endif
