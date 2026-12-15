// Draws a picture through the sharp scaler (shaders/scale.frag) with
// OpenGL, in the middle of SDL's OpenGL renderers' drawing: SDL has only
// bilinear filtering and no way to run a shader of ours.
//
// The caller has SDL draw the picture into a texture of its own size
// first and flushes SDL's queue (SDL_FlushRenderer), so the renderer's GL
// context is current, its window framebuffer bound and nothing of SDL's
// waits. This saves every piece of GL state it touches and puts it back,
// since SDL's renderers keep some of theirs (the vertex arrays, the bound
// buffer) without asking GL again.
//
// No GL headers: the few names used are declared here, and every function
// is found at run time through the caller's lookup (SDL_GL_GetProcAddress).

#include <stdarg.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

#if defined(_WIN32)
#define GLAPI __stdcall
#else
#define GLAPI
#endif

typedef unsigned int GLenum;
typedef unsigned int GLuint;
typedef int GLint;
typedef int GLsizei;
typedef float GLfloat;
typedef unsigned char GLboolean;
typedef char GLchar;

#define GL_FALSE 0
#define GL_FLOAT 0x1406
#define GL_TRIANGLE_STRIP 0x0005
#define GL_TEXTURE_2D 0x0DE1
#define GL_TEXTURE0 0x84C0
#define GL_ACTIVE_TEXTURE 0x84E0
#define GL_TEXTURE_BINDING_2D 0x8069
#define GL_TEXTURE_MIN_FILTER 0x2801
#define GL_TEXTURE_MAG_FILTER 0x2800
#define GL_NEAREST 0x2600
#define GL_VIEWPORT 0x0BA2
#define GL_SCISSOR_TEST 0x0C11
#define GL_BLEND 0x0BE2
#define GL_CURRENT_PROGRAM 0x8B8D
#define GL_ARRAY_BUFFER 0x8892
#define GL_ARRAY_BUFFER_BINDING 0x8894
#define GL_VERTEX_ATTRIB_ARRAY_ENABLED 0x8622
#define GL_VERTEX_ATTRIB_ARRAY_SIZE 0x8623
#define GL_VERTEX_ATTRIB_ARRAY_STRIDE 0x8624
#define GL_VERTEX_ATTRIB_ARRAY_TYPE 0x8625
#define GL_VERTEX_ATTRIB_ARRAY_NORMALIZED 0x886A
#define GL_VERTEX_ATTRIB_ARRAY_BUFFER_BINDING 0x889F
#define GL_VERTEX_ATTRIB_ARRAY_POINTER 0x8645
#define GL_FRAGMENT_SHADER 0x8B30
#define GL_VERTEX_SHADER 0x8B31
#define GL_COMPILE_STATUS 0x8B81
#define GL_LINK_STATUS 0x8B82

struct gl {
    void(GLAPI *GetIntegerv)(GLenum, GLint *);
    GLboolean(GLAPI *IsEnabled)(GLenum);
    void(GLAPI *Enable)(GLenum);
    void(GLAPI *Disable)(GLenum);
    void(GLAPI *Viewport)(GLint, GLint, GLsizei, GLsizei);
    void(GLAPI *ActiveTexture)(GLenum);
    void(GLAPI *BindTexture)(GLenum, GLuint);
    void(GLAPI *TexParameteri)(GLenum, GLenum, GLint);
    void(GLAPI *DrawArrays)(GLenum, GLint, GLsizei);
    GLuint(GLAPI *CreateShader)(GLenum);
    void(GLAPI *ShaderSource)(GLuint, GLsizei, const GLchar *const *, const GLint *);
    void(GLAPI *CompileShader)(GLuint);
    void(GLAPI *GetShaderiv)(GLuint, GLenum, GLint *);
    void(GLAPI *GetShaderInfoLog)(GLuint, GLsizei, GLsizei *, GLchar *);
    void(GLAPI *DeleteShader)(GLuint);
    GLuint(GLAPI *CreateProgram)(void);
    void(GLAPI *AttachShader)(GLuint, GLuint);
    void(GLAPI *BindAttribLocation)(GLuint, GLuint, const GLchar *);
    void(GLAPI *LinkProgram)(GLuint);
    void(GLAPI *GetProgramiv)(GLuint, GLenum, GLint *);
    void(GLAPI *GetProgramInfoLog)(GLuint, GLsizei, GLsizei *, GLchar *);
    void(GLAPI *DeleteProgram)(GLuint);
    void(GLAPI *UseProgram)(GLuint);
    GLint(GLAPI *GetUniformLocation)(GLuint, const GLchar *);
    void(GLAPI *Uniform1i)(GLint, GLint);
    void(GLAPI *Uniform2f)(GLint, GLfloat, GLfloat);
    void(GLAPI *Uniform4f)(GLint, GLfloat, GLfloat, GLfloat, GLfloat);
    void(GLAPI *BindBuffer)(GLenum, GLuint);
    void(GLAPI *EnableVertexAttribArray)(GLuint);
    void(GLAPI *DisableVertexAttribArray)(GLuint);
    void(GLAPI *VertexAttribPointer)(GLuint, GLint, GLenum, GLboolean, GLsizei, const void *);
    void(GLAPI *GetVertexAttribiv)(GLuint, GLenum, GLint *);
    void(GLAPI *GetVertexAttribPointerv)(GLuint, GLenum, void **);
};

struct pace_gl_scaler {
    struct gl gl;
    GLuint program;
    GLint picture, size, texel, rect;
};

static void gl_err(char *err, size_t errlen, const char *fmt, ...) {
    if (!err || errlen == 0) return;
    va_list args;
    va_start(args, fmt);
    vsnprintf(err, errlen, fmt, args);
    va_end(args);
}

static GLuint compile(struct gl *gl, GLenum kind, const char *source, char *err, size_t errlen) {
    GLuint shader = gl->CreateShader(kind);
    gl->ShaderSource(shader, 1, &source, NULL);
    gl->CompileShader(shader);
    GLint ok = 0;
    gl->GetShaderiv(shader, GL_COMPILE_STATUS, &ok);
    if (!ok) {
        char log[512] = {0};
        gl->GetShaderInfoLog(shader, sizeof log - 1, NULL, log);
        gl_err(err, errlen, "the scaler's %s shader would not compile: %s",
               kind == GL_VERTEX_SHADER ? "vertex" : "fragment", log);
        gl->DeleteShader(shader);
        return 0;
    }
    return shader;
}

void pace_gl_scaler_free(struct pace_gl_scaler *s) {
    if (!s) return;
    if (s->program) s->gl.DeleteProgram(s->program);
    free(s);
}

// Makes the scaler on the current context, from the two shaders' whole
// sources (the caller adds the #version line). `lookup` finds a GL
// function by name.
struct pace_gl_scaler *pace_gl_scaler_new(void *(*lookup)(const char *), const char *vertex,
                                          const char *fragment, char *err, size_t errlen) {
    struct pace_gl_scaler *s = calloc(1, sizeof *s);
    if (!s) {
        gl_err(err, errlen, "out of memory");
        return NULL;
    }
    struct gl *gl = &s->gl;
    int missing = 0;
#define LOAD(name) missing |= !(*(void **)&gl->name = lookup("gl" #name))
    LOAD(GetIntegerv);
    LOAD(IsEnabled);
    LOAD(Enable);
    LOAD(Disable);
    LOAD(Viewport);
    LOAD(ActiveTexture);
    LOAD(BindTexture);
    LOAD(TexParameteri);
    LOAD(DrawArrays);
    LOAD(CreateShader);
    LOAD(ShaderSource);
    LOAD(CompileShader);
    LOAD(GetShaderiv);
    LOAD(GetShaderInfoLog);
    LOAD(DeleteShader);
    LOAD(CreateProgram);
    LOAD(AttachShader);
    LOAD(BindAttribLocation);
    LOAD(LinkProgram);
    LOAD(GetProgramiv);
    LOAD(GetProgramInfoLog);
    LOAD(DeleteProgram);
    LOAD(UseProgram);
    LOAD(GetUniformLocation);
    LOAD(Uniform1i);
    LOAD(Uniform2f);
    LOAD(Uniform4f);
    LOAD(BindBuffer);
    LOAD(EnableVertexAttribArray);
    LOAD(DisableVertexAttribArray);
    LOAD(VertexAttribPointer);
    LOAD(GetVertexAttribiv);
    LOAD(GetVertexAttribPointerv);
#undef LOAD
    if (missing) {
        gl_err(err, errlen, "OpenGL 2 functions are missing");
        free(s);
        return NULL;
    }
    GLuint vs = compile(gl, GL_VERTEX_SHADER, vertex, err, errlen);
    GLuint fs = vs ? compile(gl, GL_FRAGMENT_SHADER, fragment, err, errlen) : 0;
    if (!fs) {
        if (vs) gl->DeleteShader(vs);
        free(s);
        return NULL;
    }
    s->program = gl->CreateProgram();
    gl->AttachShader(s->program, vs);
    gl->AttachShader(s->program, fs);
    // The corners at generic attribute 0, which every profile draws from.
    gl->BindAttribLocation(s->program, 0, "at");
    gl->LinkProgram(s->program);
    gl->DeleteShader(vs);
    gl->DeleteShader(fs);
    GLint ok = 0;
    gl->GetProgramiv(s->program, GL_LINK_STATUS, &ok);
    if (!ok) {
        char log[512] = {0};
        gl->GetProgramInfoLog(s->program, sizeof log - 1, NULL, log);
        gl_err(err, errlen, "the scaler's shaders would not link: %s", log);
        pace_gl_scaler_free(s);
        return NULL;
    }
    s->picture = gl->GetUniformLocation(s->program, "picture");
    s->size = gl->GetUniformLocation(s->program, "size");
    s->texel = gl->GetUniformLocation(s->program, "texel");
    s->rect = gl->GetUniformLocation(s->program, "rect");
    return s;
}

// Draws `width` x `height` texels of `texture` (a GL_TEXTURE_2D of
// `tex_w` x `tex_h`, its top row first) over the rectangle at `x`, `y`
// (from the top left) of `w` x `h` pixels, in the bound framebuffer of
// `out_h` pixels' height.
void pace_gl_scaler_draw(struct pace_gl_scaler *s, unsigned texture, float tex_w, float tex_h,
                         int width, int height, int x, int y, int w, int h, int out_h) {
    struct gl *gl = &s->gl;
    static const GLfloat corners[8] = {-1, -1, 1, -1, -1, 1, 1, 1};

    GLint program, active, bound, viewport[4], buffer;
    GLint enabled, a_size, a_stride, a_type, a_norm, a_buffer;
    void *a_pointer = NULL;
    gl->GetIntegerv(GL_CURRENT_PROGRAM, &program);
    gl->GetIntegerv(GL_ACTIVE_TEXTURE, &active);
    gl->GetIntegerv(GL_VIEWPORT, viewport);
    gl->GetIntegerv(GL_ARRAY_BUFFER_BINDING, &buffer);
    gl->GetVertexAttribiv(0, GL_VERTEX_ATTRIB_ARRAY_ENABLED, &enabled);
    gl->GetVertexAttribiv(0, GL_VERTEX_ATTRIB_ARRAY_SIZE, &a_size);
    gl->GetVertexAttribiv(0, GL_VERTEX_ATTRIB_ARRAY_STRIDE, &a_stride);
    gl->GetVertexAttribiv(0, GL_VERTEX_ATTRIB_ARRAY_TYPE, &a_type);
    gl->GetVertexAttribiv(0, GL_VERTEX_ATTRIB_ARRAY_NORMALIZED, &a_norm);
    gl->GetVertexAttribiv(0, GL_VERTEX_ATTRIB_ARRAY_BUFFER_BINDING, &a_buffer);
    gl->GetVertexAttribPointerv(0, GL_VERTEX_ATTRIB_ARRAY_POINTER, &a_pointer);
    GLboolean scissor = gl->IsEnabled(GL_SCISSOR_TEST);
    GLboolean blend = gl->IsEnabled(GL_BLEND);
    gl->ActiveTexture(GL_TEXTURE0);
    gl->GetIntegerv(GL_TEXTURE_BINDING_2D, &bound);

    gl->Disable(GL_SCISSOR_TEST);
    gl->Disable(GL_BLEND);
    gl->Viewport(x, out_h - y - h, w, h);
    gl->UseProgram(s->program);
    gl->BindTexture(GL_TEXTURE_2D, texture);
    // Texel centers are read exactly; the texture is the caller's own.
    gl->TexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
    gl->TexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
    gl->Uniform1i(s->picture, 0);
    gl->Uniform2f(s->size, (GLfloat)width, (GLfloat)height);
    gl->Uniform2f(s->texel, 1.0f / tex_w, 1.0f / tex_h);
    gl->Uniform4f(s->rect, (GLfloat)x, (GLfloat)(out_h - y), (GLfloat)w, (GLfloat)h);
    gl->BindBuffer(GL_ARRAY_BUFFER, 0);
    gl->EnableVertexAttribArray(0);
    gl->VertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, corners);
    gl->DrawArrays(GL_TRIANGLE_STRIP, 0, 4);

    // SDL's state, as it was.
    if (a_buffer) {
        gl->BindBuffer(GL_ARRAY_BUFFER, (GLuint)a_buffer);
        gl->VertexAttribPointer(0, a_size, (GLenum)a_type, (GLboolean)a_norm, a_stride, a_pointer);
    } else if (a_pointer) {
        gl->BindBuffer(GL_ARRAY_BUFFER, 0);
        gl->VertexAttribPointer(0, a_size, (GLenum)a_type, (GLboolean)a_norm, a_stride, a_pointer);
    }
    if (!enabled) gl->DisableVertexAttribArray(0);
    gl->BindBuffer(GL_ARRAY_BUFFER, (GLuint)buffer);
    gl->BindTexture(GL_TEXTURE_2D, (GLuint)bound);
    gl->ActiveTexture((GLenum)active);
    gl->UseProgram((GLuint)program);
    gl->Viewport(viewport[0], viewport[1], viewport[2], viewport[3]);
    if (scissor) gl->Enable(GL_SCISSOR_TEST);
    if (blend) gl->Enable(GL_BLEND);
}
