/* no include guard: NDEBUG may change between inclusions */
#undef assert
void _c55_assert(const char *e, const char *file, int line);
#ifdef NDEBUG
#define assert(e) ((void)0)
#else
#define assert(e) ((e) ? (void)0 : _c55_assert(#e, __FILE__, __LINE__))
#endif
