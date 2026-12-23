/*
 * Motionsmith OpenFX host shim.
 *
 * The OFX parameter and message suites contain C variadic functions
 * (paramGetValue(handle, ...), message(handle, type, id, format, ...)),
 * which stable Rust cannot define. They live here and forward to plain
 * Rust callbacks with fixed signatures.
 */
#include <stdarg.h>
#include <stdio.h>

typedef int OfxStatus;

/* Implemented in Rust (src/ofx/host.rs). */
/* Value layout of a parameter: 0 none, 1..3 = ints, 4..7 = doubles (1..4 components), 8 = string */
extern int ms_ofx_param_kind(void *param);
extern OfxStatus ms_ofx_param_get(void *param, double time, int use_time, double *d, int *i, char **s);
extern OfxStatus ms_ofx_param_set(void *param, double time, int use_time, const double *d, const int *i, const char *s);
extern OfxStatus ms_ofx_message(void *handle, const char *type, const char *text, int persistent);

static OfxStatus get_values(void *param, double time, int use_time, va_list ap)
{
    int kind = ms_ofx_param_kind(param);
    double d[4] = {0, 0, 0, 0};
    int iv[3] = {0, 0, 0};
    char *s = 0;
    OfxStatus st = ms_ofx_param_get(param, time, use_time, d, iv, &s);
    if (st != 0)
        return st;
    if (kind >= 1 && kind <= 3) {
        for (int k = 0; k < kind; k++) {
            int *p = va_arg(ap, int *);
            if (p)
                *p = iv[k];
        }
    } else if (kind >= 4 && kind <= 7) {
        for (int k = 0; k < kind - 3; k++) {
            double *p = va_arg(ap, double *);
            if (p)
                *p = d[k];
        }
    } else if (kind == 8) {
        char **p = va_arg(ap, char **);
        if (p)
            *p = s;
    }
    return 0;
}

static OfxStatus set_values(void *param, double time, int use_time, va_list ap)
{
    int kind = ms_ofx_param_kind(param);
    double d[4] = {0, 0, 0, 0};
    int iv[3] = {0, 0, 0};
    const char *s = 0;
    if (kind >= 1 && kind <= 3) {
        for (int k = 0; k < kind; k++)
            iv[k] = va_arg(ap, int);
    } else if (kind >= 4 && kind <= 7) {
        for (int k = 0; k < kind - 3; k++)
            d[k] = va_arg(ap, double);
    } else if (kind == 8) {
        s = va_arg(ap, const char *);
    }
    return ms_ofx_param_set(param, time, use_time, d, iv, s);
}

OfxStatus ms_ofx_paramGetValue(void *param, ...)
{
    va_list ap;
    va_start(ap, param);
    OfxStatus st = get_values(param, 0.0, 0, ap);
    va_end(ap);
    return st;
}

OfxStatus ms_ofx_paramGetValueAtTime(void *param, double time, ...)
{
    va_list ap;
    va_start(ap, time);
    OfxStatus st = get_values(param, time, 1, ap);
    va_end(ap);
    return st;
}

/* Derivatives are reported as zero (values are piecewise smooth in practice). */
OfxStatus ms_ofx_paramGetDerivative(void *param, double time, ...)
{
    (void)time;
    int kind = ms_ofx_param_kind(param);
    va_list ap;
    va_start(ap, time);
    if (kind >= 4 && kind <= 7) {
        for (int k = 0; k < kind - 3; k++) {
            double *p = va_arg(ap, double *);
            if (p)
                *p = 0.0;
        }
    }
    va_end(ap);
    return 0;
}

OfxStatus ms_ofx_paramGetIntegral(void *param, double t1, double t2, ...)
{
    int kind = ms_ofx_param_kind(param);
    double d[4] = {0, 0, 0, 0};
    int iv[3] = {0, 0, 0};
    char *s = 0;
    OfxStatus st = ms_ofx_param_get(param, t1, 1, d, iv, &s);
    if (st != 0)
        return st;
    va_list ap;
    va_start(ap, t2);
    if (kind >= 4 && kind <= 7) {
        for (int k = 0; k < kind - 3; k++) {
            double *p = va_arg(ap, double *);
            if (p)
                *p = d[k] * (t2 - t1);
        }
    }
    va_end(ap);
    return 0;
}

OfxStatus ms_ofx_paramSetValue(void *param, ...)
{
    va_list ap;
    va_start(ap, param);
    OfxStatus st = set_values(param, 0.0, 0, ap);
    va_end(ap);
    return st;
}

OfxStatus ms_ofx_paramSetValueAtTime(void *param, double time, ...)
{
    va_list ap;
    va_start(ap, time);
    OfxStatus st = set_values(param, time, 1, ap);
    va_end(ap);
    return st;
}

static OfxStatus format_message(void *handle, const char *type, const char *format, va_list ap, int persistent)
{
    char buf[2048];
    buf[0] = 0;
    if (format)
        vsnprintf(buf, sizeof buf, format, ap);
    return ms_ofx_message(handle, type ? type : "", buf, persistent);
}

OfxStatus ms_ofx_message_fn(void *handle, const char *type, const char *id, const char *format, ...)
{
    (void)id;
    va_list ap;
    va_start(ap, format);
    OfxStatus st = format_message(handle, type, format, ap, 0);
    va_end(ap);
    return st;
}

OfxStatus ms_ofx_set_persistent_message(void *handle, const char *type, const char *id, const char *format, ...)
{
    (void)id;
    va_list ap;
    va_start(ap, format);
    OfxStatus st = format_message(handle, type, format, ap, 1);
    va_end(ap);
    return st;
}

OfxStatus ms_ofx_clear_persistent_message(void *handle)
{
    return ms_ofx_message(handle, "", "", 2);
}
