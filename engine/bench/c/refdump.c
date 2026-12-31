#include <clang-c/Index.h>
#include <stdio.h>
#include <string.h>
#include <stdlib.h>
#include <limits.h>
static const char *root; static size_t rl;
static int mine(CXFile f, char *out){ if(!f) return 0; CXString s=clang_getFileName(f); const char*c=clang_getCString(s); char b[PATH_MAX]; int ok=c&&realpath(c,b)&&!strncmp(b,root,rl)&&b[rl]=='/'; if(ok) strcpy(out,b+rl+1); clang_disposeString(s); return ok;}
static enum CXChildVisitResult v(CXCursor c, CXCursor p, CXClientData d){
  enum CXCursorKind k=clang_getCursorKind(c); char path[PATH_MAX]; CXFile f; unsigned line,col,off;
  CXSourceLocation l=clang_getCursorLocation(c);
  CXFile ef; unsigned eo; clang_getExpansionLocation(l,&ef,0,0,&eo); clang_getSpellingLocation(l,&f,&line,&col,&off);
  int plain = ef&&f&&clang_File_isEqual(ef,f)&&eo==off;
  if (clang_isDeclaration(k) || k==CXCursor_MacroDefinition) {
    if (f&&mine(f,path)) { CXString u=clang_getCursorUSR(c), n=clang_getCursorSpelling(c); if(*clang_getCString(u)) { printf("D\t%s\t%s\t%u\t%s\t%d\t%u\t%u\n",clang_getCString(u),path,line,clang_getCString(n),k,off,clang_isCursorDefinition(c)); if(k==CXCursor_CXXMethod||k==CXCursor_FieldDecl||1){} } clang_disposeString(u);clang_disposeString(n);} 
  }
  int ref = k==CXCursor_DeclRefExpr||k==CXCursor_MemberRefExpr||k==CXCursor_TypeRef||k==CXCursor_TemplateRef||k==CXCursor_MemberRef||k==CXCursor_MacroExpansion;
  if (ref && plain && mine(f,path)) {
    CXCursor r=clang_getCursorReferenced(c);
    if(!clang_Cursor_isNull(r)&&!clang_isInvalid(clang_getCursorKind(r))){
      enum CXCursorKind rk=clang_getCursorKind(r); CXString u=clang_getCursorUSR(r), n=clang_getCursorSpelling(r);
      CXFile rf; unsigned rline; char rp[PATH_MAX]; clang_getSpellingLocation(clang_getCursorLocation(r),&rf,&rline,0,0);
      int local = (rk==CXCursor_VarDecl||rk==CXCursor_ParmDecl) && clang_getCursorLinkage(r)==CXLinkage_NoLinkage;
      if(!local && rf && mine(rf,rp)) printf("R\t%s\t%s\t%u\t%s\t%d\t%u\t%d\t%s\t%u\n",clang_getCString(u),path,line,clang_getCString(n),rk,off,k,rp,rline);
      clang_disposeString(u);clang_disposeString(n);} }
  return CXChildVisit_Recurse; }
int main(int ac,char**av){ char rb[PATH_MAX]; realpath(av[1],rb); root=rb; rl=strlen(rb); const char*src=av[2];
  CXIndex ix=clang_createIndex(0,0); CXTranslationUnit t=0;
  enum CXErrorCode e=clang_parseTranslationUnit2(ix,src,(const char*const*)av+3,ac-3,0,0,CXTranslationUnit_DetailedPreprocessingRecord|CXTranslationUnit_KeepGoing,&t);
  if(e||!t){fprintf(stderr,"fail %s\n",src);return 1;}
  unsigned n=clang_getNumDiagnostics(t),er=0; for(unsigned i=0;i<n;i++){CXDiagnostic d=clang_getDiagnostic(t,i); if(clang_getDiagnosticSeverity(d)>=CXDiagnostic_Error){ if(er++<2){CXString s=clang_formatDiagnostic(d,clang_defaultDiagnosticDisplayOptions());fprintf(stderr,"%s\n",clang_getCString(s));clang_disposeString(s);} } clang_disposeDiagnostic(d);}
  CXSourceRangeList*sk=clang_getAllSkippedRanges(t); if(sk) for(unsigned i=0;i<sk->count;i++){ CXFile f; unsigned a,b; char p[PATH_MAX]; clang_getSpellingLocation(clang_getRangeStart(sk->ranges[i]),&f,&a,0,0); clang_getSpellingLocation(clang_getRangeEnd(sk->ranges[i]),0,&b,0,0); if(mine(f,p)) printf("S\t%s\t%u\t%u\n",p,a,b);}
  clang_visitChildren(clang_getTranslationUnitCursor(t),v,0); return 0;}
