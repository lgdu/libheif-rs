// SPDX-License-Identifier: LGPL-3.0-or-later
#define _GNU_SOURCE
#include <libheif/heif.h>
#include <assert.h>
#include <dlfcn.h>
#include <inttypes.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>

static void inspect(const char *name,const uint8_t *data,int len) {
    heif_brand2 *brands=NULL;
    int count=-1;
    heif_error list=heif_list_compatible_brands(data,len,&brands,&count);
    heif_error supported=heif_has_compatible_filetype(data,len);
    heif_brand2 main=heif_read_main_brand(data,len);
    char str[5]={0,0,0,0,1};
    heif_brand_to_fourcc(main,str);
    assert(str[4]==1 && heif_fourcc_to_brand(str)==main);
    printf("%s,%d,%08" PRIx32 ",%08" PRIx32 ",%d,%d,%d,%s,%d/%d,%d/%d,%d,%d,%d,",
           name,len,main,heif_read_minor_version_brand(data,len),heif_main_brand(data,len),
           heif_check_filetype(data,len),heif_check_jpeg_filetype(data,len),
           heif_get_file_mime_type(data,len),list.code,list.subcode,supported.code,supported.subcode,
           heif_has_compatible_brand(data,len,"avif"),heif_has_compatible_brand(data,len,"mif1"),count);
    if(!list.code) for(int i=0;i<count;i++) printf("%s%08" PRIx32,i?" ":"",brands[i]);
    putchar('\n');
    heif_free_list_of_compatible_brands(brands);
}

int main(int argc,char **argv) {
    Dl_info info;
    struct stat a,b;
    assert(argc>=2 && dladdr((void*)heif_list_compatible_brands,&info));
    assert(!stat(info.dli_fname,&a) && !stat(argv[1],&b) && a.st_dev==b.st_dev && a.st_ino==b.st_ino);
    assert(!heif_fourcc_to_brand(NULL) && !heif_fourcc_to_brand("a"));
    heif_brand_to_fourcc(1,NULL);
    puts("case,bytes,major,minor,legacy,type,jpeg,mime,list,supported,avif,mif1,count,brands");
    if(argc>2) {
        for(int i=2;i<argc;i++) {
            FILE *fp=fopen(argv[i],"rb");
            assert(fp);
            uint8_t buf[8192];
            int n=(int)fread(buf,1,sizeof buf,fp);
            assert(!ferror(fp));
            fclose(fp);
            inspect("file",buf,n);
        }
        return 0;
    }
    uint8_t ftyp[4020]="\0\0\0\x1c""ftypmif1avifmif1avifavif";
    for(int n=0;n<=28;n++) inspect("prefix",ftyp,n);
    const char codes[][5]={"heic","heix","hevc","hevx","heim","heis","hevm","hevs","mif1","msf1",
        "avif","avis","vvic","vvis","evbi","evbs","j2ki","j2is","avci","avcs","jpeg","mif2",
        "mif3","miaf","isom","mp41","mp42","geo1","unif","abcd"};
    ftyp[3]=16;
    for(size_t i=0;i<sizeof codes/sizeof *codes;i++) {
        memcpy(ftyp+8,codes[i],4);
        inspect(codes[i],ftyp,16);
    }
    memcpy(ftyp+8,"mif3heic",8);
    inspect("mini-heic",ftyp,16);
    memcpy(ftyp+12,"abcd",4);
    inspect("mini-other",ftyp,16);
    uint8_t sizes[]={0,6,8,12,15,17,19,23};
    for(size_t i=0;i<sizeof sizes;i++) {
        ftyp[3]=sizes[i];
        inspect("size",ftyp,28);
    }
    const uint8_t large[]="\0\0\0\1ftyp\0\0\0\0\0\0\0\x20""avif\0\0\0\0avifmif1";
    inspect("extended",large,32);
    inspect("short64",large,13);
    ftyp[2]=15;ftyp[3]=180;
    inspect("over-limit",ftyp,sizeof ftyp);
    inspect("jpeg",(const uint8_t*)"\xff\xd8\xff\xe0\0\x10JFIF\0\1",12);
    inspect("exif",(const uint8_t*)"\xff\xd8\xff\xe1\0\x10""Exif\0\0",12);
    inspect("png",(const uint8_t*)"\x89PNG\r\n\x1a\n",8);
    inspect("free",(const uint8_t*)"\0\0\0\x10""freeheix\0\0\0\0",16);
    return 0;
}
