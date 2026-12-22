#include <CoreGraphics/CoreGraphics.h>

CGDirectDisplayID OKOMCreateDesktop(unsigned width, unsigned height);
bool OKOMExtendDesktop(CGDirectDisplayID display);
void OKOMReleaseDesktop(void);
